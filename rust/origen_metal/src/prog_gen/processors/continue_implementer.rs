use crate::ast::{Node, Processor, Return};
use crate::prog_gen::{GroupType, PGM};
use crate::Result;

/// Implements continue on a fail branch for V93K by removing any bin nodes that are
/// siblings of continue nodes. The continue nodes are also removed in the process since
/// they have now served their function.
pub struct ContinueImplementer {
    cont: bool,
}

pub fn run(node: &Node<PGM>) -> Result<Node<PGM>> {
    let mut p = ContinueImplementer { cont: false };
    let ast = node.process(&mut p)?.unwrap();
    Ok(ast)
}

impl Processor<PGM> for ContinueImplementer {
    fn on_node(&mut self, node: &Node<PGM>) -> crate::Result<Return<PGM>> {
        Ok(match &node.attrs {
            PGM::OnFailed(_) => {
                let orig = self.cont;
                if node
                    .children
                    .iter()
                    .any(|n| matches!(n.attrs, PGM::Continue))
                {
                    self.cont = true;
                }
                let children = node.process_and_box_children(self)?;
                self.cont = orig;
                if children.is_empty() {
                    Return::None
                } else {
                    Return::Replace(node.updated(None, Some(children), None))
                }
            }
            PGM::Continue => Return::None,
            PGM::Bin(_, _, _) => {
                if self.cont {
                    Return::None
                } else {
                    Return::Unmodified
                }
            }
            PGM::Test(_, _) if node.repeat() => {
                let has_continue = self.cont
                    || node.children.iter().any(|n| {
                        matches!(n.attrs, PGM::OnFailed(_))
                            && n.children.iter().any(|c| matches!(c.attrs, PGM::Continue))
                    });
                let children = node.process_and_box_children(self)?;
                let mut updated = node.updated(None, Some(children), None);
                if has_continue {
                    updated = updated.with_repeat_softbin(None);
                }
                Return::Replace(updated)
            }
            PGM::TestStr(name, flow_id, _bin, _softbin, number) if node.repeat() => {
                let has_continue = self.cont
                    || node.children.iter().any(|n| {
                        matches!(n.attrs, PGM::OnFailed(_))
                            && n.children.iter().any(|c| matches!(c.attrs, PGM::Continue))
                    });
                let children = node.process_and_box_children(self)?;
                let new_attrs = if has_continue {
                    Some(PGM::TestStr(
                        name.clone(),
                        flow_id.clone(),
                        None,
                        None,
                        *number,
                    ))
                } else {
                    None
                };
                let mut updated = node.updated(new_attrs, Some(children), None);
                if has_continue {
                    updated = updated.with_repeat_softbin(None);
                }
                Return::Replace(updated)
            }
            PGM::Group(_, _, kind, _) => match kind {
                GroupType::Flow => {
                    let on_fail = node
                        .children
                        .iter()
                        .find(|n| matches!(n.attrs, PGM::OnFailed(_)));
                    if let Some(on_fail) = on_fail {
                        let orig = self.cont;
                        if on_fail
                            .children
                            .iter()
                            .any(|n| matches!(n.attrs, PGM::Continue))
                        {
                            self.cont = true;
                        }
                        let children = node.process_and_box_children(self)?;
                        self.cont = orig;
                        Return::Replace(node.updated(None, Some(children), None))
                    } else {
                        Return::ProcessChildren
                    }
                }
                _ => Return::ProcessChildren,
            },
            _ => Return::ProcessChildren,
        })
    }
}
