use crate::ast::{Node, Processor, Return};
use crate::prog_gen::expressions::expression_variables;
use crate::prog_gen::{FlowCondition, GroupType, PGM};
use crate::Result;
use std::collections::HashMap;

/// This optimizes the condition nodes such that any adjacent flow nodes that
/// have the same condition, will be grouped together under a single condition
/// wrapper.
///
/// Input:
///
///    PGMFlow("f1")
///      PGMGroup("g1", None, GroupType::Flow, None)
///          PGMTest(1, FlowID("t1"))
///          PGMCondition(IfFlag(["bitmap"]))
///              PGMTest(2, FlowID("t2"))
///      PGMCondition(IfFlag(["bitmap"]))
///        PPPGMGroup("g1", None, GroupType::Flow, None)
///            PGMCondition(IfFlag(["x"]))
///                PGMTest(3, FlowID("t3"))
///            PGMCondition(IfFlag(["y"]))
///                PGMCondition(IfFlag(["x"]))
///                    PGMTest(4, FlowID("t4"))
///
/// Output:
///
///    PGMFlow("f1")
///        PGMGroup("g1", None, GroupType::Flow, None)
///            PGMTest(1, FlowID("t1"))
///            PGMCondition(IfFlag(["bitmap"]))
///                PGMTest(2, FlowID("t2"))
///                PGMCondition(IfFlag(["x"]))
///                    PGMTest(3, FlowID("t3"))
///                    PGMCondition(IfFlag(["y"]))
///                        PGMTest(4, FlowID("t4"))
///
pub struct Condition<'a> {
    /// Flags which tests may change, conditions on these are not combined
    volatiles: Vec<String>,
    /// Variables declared as outputs, which tests may change natively, conditions on these
    /// are not combined either
    outputs: Vec<String>,
    /// The conditions to remove from nested nodes, only their attributes are compared
    conditions_to_remove: Vec<PGM>,
    /// True within a resources block, outside of any flow kept within it
    in_resources: bool,
    /// The names of the test invocations, by their IDs
    test_names: &'a HashMap<usize, String>,
    /// Each flow group and sub-flow has its own scope of suite names, as on SMT8
    flows_have_own_scope: bool,
}

#[cfg(test)]
pub fn run(node: &Node<PGM>) -> Result<Node<PGM>> {
    let test_names = HashMap::new();
    run_with_test_names(node, &test_names, false)
}

/// Optimizes adjacent matching conditions, using the known test invocation names to avoid merging
/// expression guards whose referenced suite or flow result may be updated by the first branch.
pub fn run_with_test_names(
    node: &Node<PGM>,
    test_names: &HashMap<usize, String>,
    flows_have_own_scope: bool,
) -> Result<Node<PGM>> {
    let mut p = Condition {
        volatiles: vec![],
        outputs: super::declared_output_variables(node),
        conditions_to_remove: vec![],
        in_resources: false,
        test_names,
        flows_have_own_scope,
    };
    let ast = node.process(&mut p)?.unwrap();

    Ok(ast)
}

impl<'a> Processor<PGM> for Condition<'a> {
    fn on_node(&mut self, node: &Node<PGM>) -> crate::Result<Return<PGM>> {
        Ok(match &node.attrs {
            PGM::Volatile(flag) => {
                self.volatiles.push(flag.to_owned());
                Return::Unmodified
            }
            PGM::Resources => {
                let orig = self.in_resources;
                self.in_resources = true;
                let children = node.process_and_box_children(self);
                self.in_resources = orig;
                Return::Replace(node.updated(None, Some(children?), None))
            }
            // A flow kept within resources is a definition, which can be called from anywhere,
            // so the conditions around the block do not hold within it
            PGM::Group(_, _, GroupType::Flow, _) | PGM::SubFlow(_, _) if self.in_resources => {
                let conditions_to_remove = std::mem::take(&mut self.conditions_to_remove);
                self.in_resources = false;
                let children = self.process_kept_flow(node);
                self.in_resources = true;
                self.conditions_to_remove = conditions_to_remove;
                Return::Replace(node.updated(None, Some(children?), None))
            }
            PGM::Flow(_) | PGM::SubFlow(_, _) => {
                let children = node.process_and_box_children(self)?;
                Return::Replace(node.updated(None, Some(self.optimize(children)?), None))
            }
            PGM::Group(_name, _, kind, _fid) => match kind {
                GroupType::Flow => {
                    if self
                        .conditions_to_remove
                        .iter()
                        .any(|attrs| *attrs == node.attrs)
                    {
                        let children = node.process_and_box_children(self)?;
                        Return::InlineBoxed(self.optimize(children)?)
                    } else {
                        // Remove any nested occurences of this same group
                        self.conditions_to_remove.push(node.attrs.clone());
                        let children = node.process_and_box_children(self)?;
                        self.conditions_to_remove.pop();
                        Return::Replace(node.updated(None, Some(self.optimize(children)?), None))
                    }
                }
                _ => Return::ProcessChildren,
            },
            PGM::Condition(cond) => {
                let volatile = match cond {
                    FlowCondition::IfFlag(flags) | FlowCondition::UnlessFlag(flags) => {
                        self.is_volatile_flag(flags)
                    }
                    FlowCondition::IfExpr(_) | FlowCondition::UnlessExpr(_) => {
                        self.is_volatile_expression(cond)
                    }
                    _ => false,
                };
                if volatile {
                    let children = node.process_and_box_children(self)?;
                    Return::Replace(node.updated(None, Some(self.optimize(children)?), None))
                } else if self.expression_result_changed_by(cond, node) {
                    if self
                        .conditions_to_remove
                        .iter()
                        .any(|attrs| *attrs == node.attrs)
                    {
                        // Inline this outer matching guard (evaluated before its body runs), but do
                        // not strip nested matching guards inside its body because the body may
                        // update the referenced suite or flow result.
                        let saved = std::mem::take(&mut self.conditions_to_remove);
                        self.conditions_to_remove = saved
                            .iter()
                            .filter(|attrs| **attrs != node.attrs)
                            .cloned()
                            .collect();
                        let children = node.process_and_box_children(self);
                        self.conditions_to_remove = saved;
                        Return::InlineBoxed(self.optimize(children?)?)
                    } else {
                        let children = node.process_and_box_children(self)?;
                        Return::Replace(node.updated(None, Some(self.optimize(children)?), None))
                    }
                } else if self
                    .conditions_to_remove
                    .iter()
                    .any(|attrs| *attrs == node.attrs)
                {
                    let children = node.process_and_box_children(self)?;
                    Return::InlineBoxed(self.optimize(children)?)
                } else {
                    // Remove any nested occurences of this same group
                    self.conditions_to_remove.push(node.attrs.clone());
                    let children = node.process_and_box_children(self)?;
                    self.conditions_to_remove.pop();
                    Return::Replace(node.updated(None, Some(self.optimize(children)?), None))
                }
            }
            _ => Return::ProcessChildren,
        })
    }
}

impl<'a> Condition<'a> {
    /// Processes and optimizes the children of a flow kept within resources, from an empty set of
    /// conditions to remove. Its siblings are optimized in this scope too, combining two of them
    /// processes the combined node again.
    fn process_kept_flow(&mut self, node: &Node<PGM>) -> Result<Vec<Box<Node<PGM>>>> {
        if matches!(node.attrs, PGM::Group(..)) {
            // Remove any nested occurences of this same group, as for any group
            self.conditions_to_remove.push(node.attrs.clone());
        }
        let children = node.process_and_box_children(self);
        self.conditions_to_remove.clear();
        self.optimize(children?)
    }

    /// Returns true if any of the given flags is volatile or reads a declared output
    fn is_volatile_flag(&self, flags: &[String]) -> bool {
        flags.iter().any(|flag| {
            self.volatiles.contains(flag) || super::flag_reads_output(flag, &self.outputs)
        })
    }

    /// Returns true if the given condition is an expression which reads a volatile variable
    fn is_volatile_expression(&self, cond: &FlowCondition) -> bool {
        match cond {
            FlowCondition::IfExpr(expression) | FlowCondition::UnlessExpr(expression) => {
                expression_variables(expression)
                    .iter()
                    .any(|v| self.volatiles.contains(v) || self.outputs.contains(v))
            }
            _ => false,
        }
    }

    /// Returns true if the given condition is an expression referencing a suite or flow result
    /// (e.g. `probe.pass`) that executing `node` may update.
    fn expression_result_changed_by(&self, cond: &FlowCondition, node: &Node<PGM>) -> bool {
        match cond {
            FlowCondition::IfExpr(expression) | FlowCondition::UnlessExpr(expression) => {
                let objects = super::adjacent_if_combiner::referenced_objects(expression);
                !objects.is_empty()
                    && super::adjacent_if_combiner::executes_one_of(
                        node,
                        &objects,
                        self.test_names,
                        self.flows_have_own_scope,
                    )
            }
            _ => false,
        }
    }

    fn optimize(&mut self, nodes: Vec<Box<Node<PGM>>>) -> Result<Vec<Box<Node<PGM>>>> {
        let mut results: Vec<Box<Node<PGM>>> = vec![];
        let mut node1: Option<Box<Node<PGM>>> = None;
        for node2 in nodes {
            let n2 = node2;
            if let Some(n1) = node1 {
                if self.can_be_combined(&n1, &n2) {
                    node1 = Some(Box::new(self.combine(n1, n2)?.process(self)?.unwrap()));
                } else {
                    results.push(n1);
                    node1 = Some(n2);
                }
            } else {
                node1 = Some(n2);
            }
        }
        if let Some(n) = node1 {
            results.push(n);
        }
        Ok(results)
    }

    fn can_be_combined(&mut self, node1: &Box<Node<PGM>>, node2: &Box<Node<PGM>>) -> bool {
        if is_condition_node(node1) && is_condition_node(node2) {
            let n2_conditions = self.condition_attrs(node2, false);
            self.condition_attrs(node1, true)
                .iter()
                .any(|n| n2_conditions.iter().any(|n2| n == n2))
        } else {
            false
        }
    }

    fn combine(&mut self, node1: Box<Node<PGM>>, node2: Box<Node<PGM>>) -> Result<Box<Node<PGM>>> {
        let mut n1_conditions = self.conditions(&node1, true);
        {
            let n2_conditions = self.condition_attrs(&node2, false);
            n1_conditions.retain(|n1| n2_conditions.iter().any(|n2| n1.attrs == **n2));
        }
        let n = n1_conditions.len();
        for node in &n1_conditions {
            self.conditions_to_remove.push(node.attrs.clone());
        }
        let node1 = node1.process(self)?.unwrap();
        let node2 = node2.process(self)?.unwrap();
        for _ in 0..n {
            self.conditions_to_remove.pop();
        }
        let mut node = n1_conditions.pop().unwrap();
        node.add_children(vec![node1, node2]);
        n1_conditions.reverse();
        for mut n in n1_conditions {
            n.add_child(node);
            node = n;
        }
        Ok(Box::new(node))
    }

    fn conditions(&self, node: &Box<Node<PGM>>, check_result_change: bool) -> Vec<Node<PGM>> {
        let mut results = vec![];
        match &node.attrs {
            PGM::Condition(cond) => match cond {
                FlowCondition::IfEnable(flags)
                | FlowCondition::UnlessEnable(flags)
                | FlowCondition::IfFlag(flags)
                | FlowCondition::UnlessFlag(flags) => {
                    if !self.is_volatile_flag(flags) {
                        results.push(node.updated(None, Some(vec![]), None));
                        // If potentially another condition is a direct child
                        if node.children.len() == 1 {
                            let mut r = self
                                .conditions(node.children.first().unwrap(), check_result_change);
                            results.append(&mut r);
                        }
                    }
                }
                FlowCondition::IfExpr(_) | FlowCondition::UnlessExpr(_)
                    if self.is_volatile_expression(cond)
                        || (check_result_change
                            && self.expression_result_changed_by(cond, node)) => {}
                _ => {
                    results.push(node.updated(None, Some(vec![]), None));
                    // If potentially another condition is a direct child
                    if node.children.len() == 1 {
                        let mut r =
                            self.conditions(node.children.first().unwrap(), check_result_change);
                        results.append(&mut r);
                    }
                }
            },
            PGM::Group(_, _, kind, _) => {
                if matches!(kind, GroupType::Flow) {
                    results.push(node.updated(None, Some(vec![]), None));
                    if node.children.len() == 1 {
                        let mut r =
                            self.conditions(node.children.first().unwrap(), check_result_change);
                        results.append(&mut r);
                    }
                }
            }
            _ => {}
        }
        results
    }

    /// The attributes of `conditions()`, without copying the nodes
    fn condition_attrs<'b>(
        &self,
        node: &'b Box<Node<PGM>>,
        check_result_change: bool,
    ) -> Vec<&'b PGM> {
        let mut results = vec![];
        self.collect_condition_attrs(node, check_result_change, &mut results);
        results
    }

    fn collect_condition_attrs<'b>(
        &self,
        node: &'b Box<Node<PGM>>,
        check_result_change: bool,
        results: &mut Vec<&'b PGM>,
    ) {
        match &node.attrs {
            PGM::Condition(cond) => match cond {
                FlowCondition::IfEnable(flags)
                | FlowCondition::UnlessEnable(flags)
                | FlowCondition::IfFlag(flags)
                | FlowCondition::UnlessFlag(flags) => {
                    if !self.is_volatile_flag(flags) {
                        results.push(&node.attrs);
                        // If potentially another condition is a direct child
                        if node.children.len() == 1 {
                            self.collect_condition_attrs(
                                node.children.first().unwrap(),
                                check_result_change,
                                results,
                            );
                        }
                    }
                }
                FlowCondition::IfExpr(_) | FlowCondition::UnlessExpr(_)
                    if self.is_volatile_expression(cond)
                        || (check_result_change
                            && self.expression_result_changed_by(cond, node)) => {}
                _ => {
                    results.push(&node.attrs);
                    // If potentially another condition is a direct child
                    if node.children.len() == 1 {
                        self.collect_condition_attrs(
                            node.children.first().unwrap(),
                            check_result_change,
                            results,
                        );
                    }
                }
            },
            PGM::Group(_, _, kind, _) => {
                if matches!(kind, GroupType::Flow) {
                    results.push(&node.attrs);
                    if node.children.len() == 1 {
                        self.collect_condition_attrs(
                            node.children.first().unwrap(),
                            check_result_change,
                            results,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn is_condition_node(node: &Box<Node<PGM>>) -> bool {
    matches!(node.attrs, PGM::Condition(_))
        || matches!(node.attrs, PGM::Group(_, _, GroupType::Flow, _))
}

#[cfg(test)]
mod tests {
    use super::run;
    use crate::prog_gen::{FlowCondition, FlowID, GroupType, PGM};
    use crate::Result;

    #[test]
    fn wraps_adjacent_nodes_that_share_the_same_conditions() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Test, 1, FlowID::from_int(1)),
            node!(PGM::Condition, FlowCondition::IfEnable(vec!["bitmap".to_string()]) =>
                node!(PGM::Test, 2, FlowID::from_int(2))
            ),
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(1)]) =>
                node!(PGM::Condition, FlowCondition::IfEnable(vec!["bitmap".to_string()]) =>
                    node!(PGM::Test, 3, FlowID::from_int(3))
                ),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Test, 1, FlowID::from_int(1)),
            node!(PGM::Condition, FlowCondition::IfEnable(vec!["bitmap".to_string()]) =>
                node!(PGM::Test, 2, FlowID::from_int(2)),
                node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(1)]) =>
                    node!(PGM::Test, 3, FlowID::from_int(3)),
                ),
            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn wraps_nested_conditions() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Test, 1, FlowID::from_int(1)),
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["bitmap".to_string()]) =>
                node!(PGM::Test, 2, FlowID::from_int(2)),
            ),
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["bitmap".to_string()]) =>
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["x".to_string()]) =>
                    node!(PGM::Test, 3, FlowID::from_int(3)),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["y".to_string()]) =>
                    node!(PGM::Condition, FlowCondition::IfFlag(vec!["x".to_string()]) =>
                        node!(PGM::Test, 4, FlowID::from_int(4)),
                    ),
                ),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Test, 1, FlowID::from_int(1)),
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["bitmap".to_string()]) =>
                node!(PGM::Test, 2, FlowID::from_int(2)),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["x".to_string()]) =>
                    node!(PGM::Test, 3, FlowID::from_int(3)),
                    node!(PGM::Condition, FlowCondition::IfFlag(vec!["y".to_string()]) =>
                        node!(PGM::Test, 4, FlowID::from_int(4)),
                    ),
                ),

            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn optimizes_groups_too() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Test, 1, FlowID::from_int(1)),
            node!(PGM::Group, "G1".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g1")) =>
                node!(PGM::Test, 2, FlowID::from_int(2)),
            ),
            node!(PGM::Group, "G1".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g1")) =>
                node!(PGM::Group, "G2".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g2")) =>
                    node!(PGM::Test, 3, FlowID::from_int(3)),
                ),
                node!(PGM::Group, "G2".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g2")) =>
                    node!(PGM::Group, "G3".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g3")) =>
                        node!(PGM::Test, 4, FlowID::from_int(4)),
                    ),
                ),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Test, 1, FlowID::from_int(1)),
            node!(PGM::Group, "G1".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g1")) =>
                node!(PGM::Test, 2, FlowID::from_int(2)),
                node!(PGM::Group, "G2".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g2")) =>
                    node!(PGM::Test, 3, FlowID::from_int(3)),
                    node!(PGM::Group, "G3".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g3")) =>
                        node!(PGM::Test, 4, FlowID::from_int(4)),
                    ),
                ),
            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn combined_condition_and_group_test() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Group, "G1".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g1")) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
                node!(PGM::Condition, FlowCondition::IfEnable(vec!["bitmap".to_string()]) =>
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                ),
            ),
            node!(PGM::Condition, FlowCondition::IfEnable(vec!["bitmap".to_string()]) =>
                node!(PGM::Group, "G1".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g1")) =>
                    node!(PGM::Condition, FlowCondition::IfFlag(vec!["x".to_string()]) =>
                        node!(PGM::Test, 3, FlowID::from_int(3)),
                    ),
                    node!(PGM::Condition, FlowCondition::IfFlag(vec!["y".to_string()]) =>
                        node!(PGM::Condition, FlowCondition::IfFlag(vec!["x".to_string()]) =>
                            node!(PGM::Test, 4, FlowID::from_int(4)),
                        ),
                    ),
                ),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Group, "G1".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g1")) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
                node!(PGM::Condition, FlowCondition::IfEnable(vec!["bitmap".to_string()]) =>
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                    node!(PGM::Condition, FlowCondition::IfFlag(vec!["x".to_string()]) =>
                        node!(PGM::Test, 3, FlowID::from_int(3)),
                        node!(PGM::Condition, FlowCondition::IfFlag(vec!["y".to_string()]) =>
                            node!(PGM::Test, 4, FlowID::from_int(4)),
                        ),
                    ),

                ),
            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn optimizes_jobs() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
                node!(PGM::Condition, FlowCondition::IfEnable(vec!["bitmap".to_string()]) =>
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                ),
            ),
            node!(PGM::Condition, FlowCondition::IfEnable(vec!["bitmap".to_string()]) =>
                node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string()]) =>
                    node!(PGM::Condition, FlowCondition::IfFlag(vec!["x".to_string()]) =>
                        node!(PGM::Test, 3, FlowID::from_int(3)),
                    ),
                    node!(PGM::Condition, FlowCondition::IfFlag(vec!["y".to_string()]) =>
                        node!(PGM::Condition, FlowCondition::IfFlag(vec!["x".to_string()]) =>
                            node!(PGM::Test, 4, FlowID::from_int(4)),
                        ),
                    ),
                ),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
                node!(PGM::Condition, FlowCondition::IfEnable(vec!["bitmap".to_string()]) =>
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                    node!(PGM::Condition, FlowCondition::IfFlag(vec!["x".to_string()]) =>
                        node!(PGM::Test, 3, FlowID::from_int(3)),
                        node!(PGM::Condition, FlowCondition::IfFlag(vec!["y".to_string()]) =>
                            node!(PGM::Test, 4, FlowID::from_int(4)),
                        ),
                    ),
                ),
            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn job_optimization_test_2() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
            ),
            node!(PGM::Test, 2, FlowID::from_int(2)),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 3, FlowID::from_int(3)),
            ),
            node!(PGM::Test, 4, FlowID::from_int(4)),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 5, FlowID::from_int(5)),
            ),
            node!(PGM::Test, 6, FlowID::from_int(6)),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 7, FlowID::from_int(7)),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
            ),
            node!(PGM::Test, 2, FlowID::from_int(2)),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 3, FlowID::from_int(3)),
            ),
            node!(PGM::Test, 4, FlowID::from_int(4)),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 5, FlowID::from_int(5)),
            ),
            node!(PGM::Test, 6, FlowID::from_int(6)),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 7, FlowID::from_int(7)),
            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn job_optimization_test_3() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
            ),
            node!(PGM::Test, 2, FlowID::from_int(2)),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 3, FlowID::from_int(3)),
            ),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 4, FlowID::from_int(4)),
            ),
            node!(PGM::Test, 5, FlowID::from_int(5)),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 6, FlowID::from_int(6)),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
            ),
            node!(PGM::Test, 2, FlowID::from_int(2)),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 3, FlowID::from_int(3)),
                node!(PGM::Test, 4, FlowID::from_int(4)),
            ),
            node!(PGM::Test, 5, FlowID::from_int(5)),
            node!(PGM::Condition, FlowCondition::IfJob(vec!["p1".to_string(), "p2".to_string()]) =>
                node!(PGM::Test, 6, FlowID::from_int(6)),
            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn test_result_optimization_test() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Test, 1, FlowID::from_int(1)),
            node!(PGM::Test, 2, FlowID::from_int(2)),
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(1)]) =>
                node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(2)]) =>
                    node!(PGM::Test, 3, FlowID::from_int(3)),
                ),
            ),
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(2)]) =>
                node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(1)]) =>
                    node!(PGM::Test, 4, FlowID::from_int(4)),
                ),
            ),
            node!(PGM::Log, "Embedded conditional tests 1".to_string()),
            node!(PGM::Test, 5, FlowID::from_int(5)),
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(5)]) =>
                node!(PGM::Test, 6, FlowID::from_int(6)),
            ),
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(5)]) =>
                node!(PGM::Test, 7, FlowID::from_int(7)),
            ),
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(7)]) =>
                node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(5)]) =>
                    node!(PGM::Test, 8, FlowID::from_int(8)),
                ),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Test, 1, FlowID::from_int(1)),
            node!(PGM::Test, 2, FlowID::from_int(2)),
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(1)]) =>
                node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(2)]) =>
                    node!(PGM::Test, 3, FlowID::from_int(3)),
                    node!(PGM::Test, 4, FlowID::from_int(4)),
                ),
            ),
            node!(PGM::Log, "Embedded conditional tests 1".to_string()),
            node!(PGM::Test, 5, FlowID::from_int(5)),
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(5)]) =>
                node!(PGM::Test, 6, FlowID::from_int(6)),
                node!(PGM::Test, 7, FlowID::from_int(7)),
                node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_int(7)]) =>
                    node!(PGM::Test, 8, FlowID::from_int(8)),
                ),
            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn test_result_optimization_test_2() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Log, "Test that if_any_failed works".to_string()),
            node!(PGM::Test, 1, FlowID::from_int(1)),
            node!(PGM::Test, 2, FlowID::from_int(2)),
            node!(PGM::Condition, FlowCondition::IfAnyFailed(vec![FlowID::from_int(1), FlowID::from_int(2)]) =>
                node!(PGM::Test, 3, FlowID::from_int(3)),
            ),
            node!(PGM::Log, "Test the block form of if_any_failed".to_string()),
            node!(PGM::Test, 4, FlowID::from_int(4)),
            node!(PGM::Test, 5, FlowID::from_int(5)),
            node!(PGM::Condition, FlowCondition::IfAnyFailed(vec![FlowID::from_int(4), FlowID::from_int(5)]) =>
                node!(PGM::Test, 6, FlowID::from_int(6)),
            ),
            node!(PGM::Condition, FlowCondition::IfAnyFailed(vec![FlowID::from_int(4), FlowID::from_int(5)]) =>
                node!(PGM::Test, 7, FlowID::from_int(7)),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Log, "Test that if_any_failed works".to_string()),
            node!(PGM::Test, 1, FlowID::from_int(1)),
            node!(PGM::Test, 2, FlowID::from_int(2)),
            node!(PGM::Condition, FlowCondition::IfAnyFailed(vec![FlowID::from_int(1), FlowID::from_int(2)]) =>
                node!(PGM::Test, 3, FlowID::from_int(3)),
            ),
            node!(PGM::Log, "Test the block form of if_any_failed".to_string()),
            node!(PGM::Test, 4, FlowID::from_int(4)),
            node!(PGM::Test, 5, FlowID::from_int(5)),
            node!(PGM::Condition, FlowCondition::IfAnyFailed(vec![FlowID::from_int(4), FlowID::from_int(5)]) =>
                node!(PGM::Test, 6, FlowID::from_int(6)),
                node!(PGM::Test, 7, FlowID::from_int(7)),
            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn adjacent_group_optimization_test() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Group, "additional_erase".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g1")) =>
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["additional_erase".to_string()]) =>
                    node!(PGM::Condition, FlowCondition::IfJob(vec!["fr".to_string()]) =>
                        node!(PGM::Test, 1, FlowID::from_int(1)),
                    ),
                ),
            ),
            node!(PGM::Group, "additional_erase".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g1")) =>
                node!(PGM::Condition, FlowCondition::IfJob(vec!["fr".to_string()]) =>
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                ),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Group, "additional_erase".to_string(), None, GroupType::Flow, Some(FlowID::from_str("g1")) =>
                node!(PGM::Condition, FlowCondition::IfJob(vec!["fr".to_string()]) =>
                    node!(PGM::Condition, FlowCondition::IfFlag(vec!["additional_erase".to_string()]) =>
                            node!(PGM::Test, 1, FlowID::from_int(1)),
                    ),
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                ),
            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn removes_duplicate_conditions() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["data_collection".to_string()]) =>
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["data_collection".to_string()]) =>
                    node!(PGM::Test, 1, FlowID::from_int(1)),
                ),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["data_collection".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
            ),
        );

        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn flag_conditions_are_not_optimized_when_marked_as_volatile() -> Result<()> {
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["my_flag".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1) =>
                    node!(PGM::OnFailed, FlowID::from_int(1) =>
                        node!(PGM::SetFlag, "$My_Mixed_Flag".to_string(), true, false),
                        node!(PGM::Continue),
                    ),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["$My_Mixed_Flag".to_string()]) =>
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["my_flag".to_string()]) =>
                    node!(PGM::Test, 3, FlowID::from_int(3)),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["my_flag".to_string()]) =>
                    node!(PGM::Test, 4, FlowID::from_int(4)),
                ),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["my_flag".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1) =>
                    node!(PGM::OnFailed, FlowID::from_int(1) =>
                        node!(PGM::SetFlag, "$My_Mixed_Flag".to_string(), true, false),
                        node!(PGM::Continue),
                    ),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["$My_Mixed_Flag".to_string()]) =>
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                ),
                node!(PGM::Test, 3, FlowID::from_int(3)),
                node!(PGM::Test, 4, FlowID::from_int(4)),
            ),
        );

        assert_eq!(output, run(&input)?);

        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Volatile, "my_flag".to_string()),
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["my_flag".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1) =>
                    node!(PGM::OnFailed, FlowID::from_int(1) =>
                        node!(PGM::SetFlag, "$My_Mixed_Flag".to_string(), true, false),
                        node!(PGM::Continue),
                    ),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["$My_Mixed_Flag".to_string()]) =>
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["my_flag".to_string()]) =>
                    node!(PGM::Test, 3, FlowID::from_int(3)),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["my_flag".to_string()]) =>
                    node!(PGM::Test, 4, FlowID::from_int(4)),
                ),
            ),
        );

        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Volatile, "my_flag".to_string()),
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["my_flag".to_string()]) =>
                node!(PGM::Test, 1, FlowID::from_int(1) =>
                    node!(PGM::OnFailed, FlowID::from_int(1) =>
                        node!(PGM::SetFlag, "$My_Mixed_Flag".to_string(), true, false),
                        node!(PGM::Continue),
                    ),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["$My_Mixed_Flag".to_string()]) =>
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["my_flag".to_string()]) =>
                    node!(PGM::Test, 3, FlowID::from_int(3)),
                ),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["my_flag".to_string()]) =>
                    node!(PGM::Test, 4, FlowID::from_int(4)),
                ),
            ),
        );

        assert_eq!(output, run(&input)?);

        Ok(())
    }

    #[test]
    fn conditions_on_declared_output_variables_are_not_combined() -> Result<()> {
        // A test method may change a declared output, so the second condition must be
        // evaluated again, wherever the variable is declared
        for (cond, name) in [
            (FlowCondition::IfExpr("mode == 6".to_string()), "mode"),
            (FlowCondition::IfFlag(vec!["DEBUG".to_string()]), "DEBUG"),
            // Flags are rendered upper case, this reads the declared DEBUG
            (FlowCondition::IfFlag(vec!["debug".to_string()]), "DEBUG"),
            // Any operand of a flag condition
            (
                FlowCondition::IfFlag(vec!["STATIC".to_string(), "DEBUG".to_string()]),
                "DEBUG",
            ),
        ] {
            let input = node!(PGM::Flow, "f1".to_string() =>
                node!(PGM::Condition, cond.clone() =>
                    node!(PGM::Test, 1, FlowID::from_int(1)),
                ),
                node!(PGM::Condition, cond.clone() =>
                    node!(PGM::Test, 2, FlowID::from_int(2)),
                    node!(PGM::Condition, cond.clone() =>
                        node!(PGM::Test, 3, FlowID::from_int(3)),
                    ),
                ),
                node!(PGM::OutputVariable, name.to_string()),
            );

            assert_eq!(input, run(&input)?);
        }

        // Expressions on other variables are still combined
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("other == 6".to_string()) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
            ),
            node!(PGM::Condition, FlowCondition::IfExpr("other == 6".to_string()) =>
                node!(PGM::Test, 2, FlowID::from_int(2)),
            ),
            node!(PGM::OutputVariable, "mode".to_string()),
        );
        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("other == 6".to_string()) =>
                node!(PGM::Test, 1, FlowID::from_int(1)),
                node!(PGM::Test, 2, FlowID::from_int(2)),
            ),
            node!(PGM::OutputVariable, "mode".to_string()),
        );
        assert_eq!(output, run(&input)?);
        Ok(())
    }

    #[test]
    fn suite_result_expression_guards_are_not_combined_when_first_branch_executes_suite(
    ) -> Result<()> {
        use super::run_with_test_names;
        use std::collections::HashMap;

        let names = HashMap::from([
            (1, "probe".to_string()),
            (2, "other".to_string()),
            (3, "later".to_string()),
        ]);

        // Object-based repeat and name-based repeat under matching IfExpr / UnlessExpr guards
        for cond in [
            FlowCondition::IfExpr("probe.pass".to_string()),
            FlowCondition::UnlessExpr("probe.pass".to_string()),
        ] {
            for repeat_node in [
                node!(PGM::Test, 1, FlowID::from_int(10)).with_repeat(true),
                node!(
                    PGM::TestStr,
                    "probe".to_string(),
                    FlowID::from_str("probe_rep"),
                    None,
                    None,
                    None
                )
                .with_repeat(true),
            ] {
                let input = node!(PGM::Flow, "f1".to_string() =>
                    node!(PGM::Condition, cond.clone() => repeat_node),
                    node!(PGM::Condition, cond.clone() =>
                        node!(PGM::Test, 3, FlowID::from_int(30)),
                    ),
                );
                assert_eq!(input, run_with_test_names(&input, &names, true)?);
            }
        }

        // When the first branch runs an unrelated suite, matching guards still combine,
        // and if the second branch executes `probe`, a third matching guard stays separate.
        let input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 2, FlowID::from_int(20)),
            ),
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 1, FlowID::from_int(10)).with_repeat(true),
            ),
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 3, FlowID::from_int(30)),
            ),
        );
        let output = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 2, FlowID::from_int(20)),
                node!(PGM::Test, 1, FlowID::from_int(10)).with_repeat(true),
            ),
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 3, FlowID::from_int(30)),
            ),
        );
        assert_eq!(output, run_with_test_names(&input, &names, true)?);

        // Nested matching guard after executing `probe` is preserved (not stripped as duplicate)
        let nested_input = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 1, FlowID::from_int(10)).with_repeat(true),
                node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                    node!(PGM::Test, 3, FlowID::from_int(30)),
                ),
            ),
        );
        assert_eq!(
            nested_input,
            run_with_test_names(&nested_input, &names, true)?
        );

        // Combining into a second branch that executes `probe` and then has a nested `probe.pass`
        // guard inlines only the entry guard, preserving the post-repeat nested guard.
        let nested_second = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 2, FlowID::from_int(20)),
            ),
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 1, FlowID::from_int(10)).with_repeat(true),
                node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                    node!(PGM::Test, 3, FlowID::from_int(30)),
                ),
            ),
        );
        let nested_second_expected = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 2, FlowID::from_int(20)),
                node!(PGM::Test, 1, FlowID::from_int(10)).with_repeat(true),
                node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                    node!(PGM::Test, 3, FlowID::from_int(30)),
                ),
            ),
        );
        assert_eq!(
            nested_second_expected,
            run_with_test_names(&nested_second, &names, true)?
        );

        // A suite with the same name inside a nested flow only blocks combining when flows share
        // one suite scope.
        let scoped = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(
                    PGM::Group,
                    "nested".to_string(),
                    None,
                    GroupType::Flow,
                    Some(FlowID::from_str("n")) =>
                    node!(PGM::Test, 1, FlowID::from_int(10))
                ),
            ),
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 3, FlowID::from_int(30)),
            ),
        );
        let scoped_combined = node!(PGM::Flow, "f1".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(
                    PGM::Group,
                    "nested".to_string(),
                    None,
                    GroupType::Flow,
                    Some(FlowID::from_str("n")) =>
                    node!(PGM::Test, 1, FlowID::from_int(10))
                ),
                node!(PGM::Test, 3, FlowID::from_int(30)),
            ),
        );
        assert_eq!(scoped_combined, run_with_test_names(&scoped, &names, true)?);
        assert_eq!(scoped, run_with_test_names(&scoped, &names, false)?);

        Ok(())
    }
}
