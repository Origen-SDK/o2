use super::ast::AST;
use super::processors::ToString;
//use crate::{Error, Operation, STATUS};
use crate::ast::processor::{Processor, Return};
use crate::Result;
use std::fmt::{self, Debug, Display};
use std::io::Write;

pub trait Attrs: Clone + std::cmp::PartialEq + serde::Serialize + Display + Debug {}
impl<T: Clone + std::cmp::PartialEq + serde::Serialize + Display + Debug> Attrs for T {}

#[derive(Clone, PartialEq, Serialize, Debug)]
pub struct Node<T> {
    pub attrs: T,
    info: Info,
    /// True when the node's content was given as a list, e.g. the flags of a condition, which
    /// a renderer may format differently from a single value, see list_form()
    #[serde(skip)]
    list_form: bool,
    /// True when the node is a condition which a renderer may lay out as Origen 1 lays out a
    /// `whenever` block, see whenever()
    #[serde(skip)]
    whenever: bool,
    /// True when the node represents an invocation created without an explicit name, e.g. an
    /// IG-XL flow line created by `new_flow_line()`, see unnamed()
    #[serde(skip)]
    unnamed: bool,
    /// Optional typed setupRef payload attached to a `PGM::SetAttr` node.
    #[serde(skip_serializing_if = "Option::is_none")]
    setup_ref_value: Option<Box<crate::prog_gen::SetupRefValue>>,
    /// True when a test execution node repeats an already-declared test suite rather than
    /// declaring a new one (e.g. on V93K SMT8), see repeat()
    #[serde(skip)]
    repeat: bool,
    /// Optional per-run test number override for a repeated suite execution, see repeat_number()
    #[serde(skip)]
    repeat_number: Option<usize>,
    /// Optional per-run softbin override for a repeated suite execution, see repeat_softbin()
    #[serde(skip)]
    repeat_softbin: Option<usize>,
    /// Optional non-serialized flow-call kind (external flow call or repeated sub-flow),
    /// kept by node-copying methods such as updated() and replace_children()
    #[serde(skip)]
    flow_call: Option<Box<FlowCallKind>>,
    /// Optional non-serialized flow-file placement, naming, and empty-flow options,
    /// kept by node-copying methods such as updated() and replace_children()
    #[serde(skip)]
    flow_file_options: Option<Box<FlowFileOptions>>,
    pub meta: Option<Meta>,
    pub children: Vec<Box<Node<T>>>,
}

/// Non-serialized flow-call metadata attached to a flow node (e.g. `PGM::SubFlow`),
/// allowing native external flow calls and repeated sub-flow executions without adding
/// new variants to public exhaustive AST enums or changing serialized ASTs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FlowCallKind {
    External {
        path: String,
        params: Vec<(String, String)>,
    },
    Repeat,
}

/// Non-serialized flow-file placement, naming, and empty-flow suppression options attached to
/// flow nodes (`PGM::Flow`, `PGM::SubFlow`, `PGM::Group`), preserving exhaustive public AST
/// enum matches and serialized AST compatibility.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlowFileOptions {
    pub file_beside_caller: bool,
    pub file_name: Option<String>,
    pub omit_if_empty: bool,
}

impl FlowFileOptions {
    pub fn is_default(&self) -> bool {
        !self.file_beside_caller && self.file_name.is_none() && !self.omit_if_empty
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Meta {
    pub filename: Option<String>,
    pub lineno: Option<usize>,
}

impl<T: Attrs> fmt::Display for Node<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let string_val = self.to_string();
        write!(f, "{}", string_val)
    }
}

impl<T: Attrs> PartialEq<AST<T>> for Node<T> {
    fn eq(&self, ast: &AST<T>) -> bool {
        *self == ast.to_node()
    }
}

enum PostProcessAction {
    None,
    Unwrap,
}

enum Handler {
    OnNode,
    OnEndOfBlock,
    OnProcessedNode,
}

#[derive(Clone, Debug, PartialEq, Serialize, Copy)]
enum Info {
    None,
    Inline,
}

impl<T: Attrs> Node<T> {
    pub fn new(attrs: T) -> Node<T> {
        Node {
            attrs: attrs,
            info: Info::None,
            list_form: false,
            whenever: false,
            unnamed: false,
            setup_ref_value: None,
            repeat: false,
            repeat_number: None,
            repeat_softbin: None,
            flow_call: None,
            flow_file_options: None,
            children: Vec::new(),
            meta: None,
        }
    }

    pub fn new_with_meta(attrs: T, meta: Option<Meta>) -> Node<T> {
        Node {
            attrs: attrs,
            info: Info::None,
            list_form: false,
            whenever: false,
            unnamed: false,
            setup_ref_value: None,
            repeat: false,
            repeat_number: None,
            repeat_softbin: None,
            flow_call: None,
            flow_file_options: None,
            children: Vec::new(),
            meta: meta,
        }
    }

    pub fn new_with_children(attrs: T, children: Vec<Node<T>>) -> Node<T> {
        Node {
            attrs: attrs,
            info: Info::None,
            list_form: false,
            whenever: false,
            unnamed: false,
            setup_ref_value: None,
            repeat: false,
            repeat_number: None,
            repeat_softbin: None,
            flow_call: None,
            flow_file_options: None,
            children: children.into_iter().map(|n| Box::new(n)).collect(),
            meta: None,
        }
    }

    pub fn unwrap(&mut self) -> Option<Node<T>> {
        match self.children.pop() {
            None => None,
            Some(n) => Some(*n),
        }
    }

    /// Returns true if the node's content was given as a list rather than as a single value, e.g.
    /// the flags of a condition given as `["A"]` rather than `"A"`. It is false by default, it is
    /// kept by the methods which copy a node, e.g. updated(), and not by those which make a new one.
    pub fn list_form(&self) -> bool {
        self.list_form
    }

    /// Returns a copy of the node, marked as having its content given as a list or not, see
    /// list_form()
    pub fn with_list_form(mut self, list_form: bool) -> Node<T> {
        self.list_form = list_form;
        self
    }

    /// Returns true if the node is a condition given as Origen 1's `whenever`, e.g. an
    /// `if_expr` called with `whenever=True`, which a renderer may lay out as Origen 1 lays out
    /// a `whenever` block. It is false by default and kept by the methods which copy a node,
    /// e.g. updated(), like list_form().
    pub fn whenever(&self) -> bool {
        self.whenever
    }

    /// Returns a copy of the node, marked as given as a `whenever` or not, see whenever()
    pub fn with_whenever(mut self, whenever: bool) -> Node<T> {
        self.whenever = whenever;
        self
    }

    /// Returns true if the node represents an invocation created without an explicit name, e.g.
    /// an IG-XL flow line created by `new_flow_line()`. It is false by default, kept by the
    /// methods which copy a node, e.g. updated(), and omitted from serialization.
    pub fn unnamed(&self) -> bool {
        self.unnamed
    }

    /// Returns a copy of the node, marked as unnamed or not, see unnamed()
    pub fn with_unnamed(mut self, unnamed: bool) -> Node<T> {
        self.unnamed = unnamed;
        self
    }

    /// Returns true if the node marks a repeated execution of an already-declared test suite,
    /// e.g. on V93K SMT8. It is false by default, it is kept by the methods which copy a node,
    /// e.g. updated(), and not by those which make a new one.
    pub fn repeat(&self) -> bool {
        self.repeat
    }

    /// Returns a copy of the node, marked as repeating an already-declared test suite or not,
    /// see repeat()
    pub fn with_repeat(mut self, repeat: bool) -> Node<T> {
        self.repeat = repeat;
        self
    }

    /// Returns the optional per-run test number override on a repeated test execution node.
    pub fn repeat_number(&self) -> Option<usize> {
        self.repeat_number
    }

    /// Returns a copy of the node with the given per-run repeat test number override.
    pub fn with_repeat_number(mut self, number: Option<usize>) -> Node<T> {
        self.repeat_number = number;
        self
    }

    /// Returns the optional per-run softbin override on a repeated test execution node.
    pub fn repeat_softbin(&self) -> Option<usize> {
        self.repeat_softbin
    }

    /// Returns a copy of the node with the given per-run repeat softbin override.
    pub fn with_repeat_softbin(mut self, softbin: Option<usize>) -> Node<T> {
        self.repeat_softbin = softbin;
        self
    }

    /// Returns true if this node represents a call to an external flow (no child flow file
    /// is generated for it).
    pub fn is_external_flow(&self) -> bool {
        matches!(
            self.flow_call.as_deref(),
            Some(FlowCallKind::External { .. })
        )
    }

    /// Returns the qualified target path when this node is an external flow call.
    pub fn external_flow_path(&self) -> Option<&str> {
        match self.flow_call.as_deref() {
            Some(FlowCallKind::External { path, .. }) => Some(path.as_str()),
            _ => None,
        }
    }

    /// Returns the ordered `(param_name, value_expr)` assignments when this node is an external
    /// flow call.
    pub fn external_flow_params(&self) -> Option<&[(String, String)]> {
        match self.flow_call.as_deref() {
            Some(FlowCallKind::External { params, .. }) => Some(params.as_slice()),
            _ => None,
        }
    }

    /// Returns true if this node represents re-executing an already-declared sub-flow instance
    /// in the same enclosing flow.
    pub fn is_repeated_flow(&self) -> bool {
        matches!(self.flow_call.as_deref(), Some(FlowCallKind::Repeat))
    }

    /// Marks a node as an external flow call with its qualified target path and call-site
    /// parameter assignments.
    pub(crate) fn with_external_flow(
        mut self,
        path: String,
        params: Vec<(String, String)>,
    ) -> Node<T> {
        self.flow_call = Some(Box::new(FlowCallKind::External { path, params }));
        self
    }

    /// Marks a node as a repeated execution of an already-declared sub-flow.
    pub(crate) fn with_repeated_flow(mut self) -> Node<T> {
        self.flow_call = Some(Box::new(FlowCallKind::Repeat));
        self
    }

    /// Returns true if a sub-flow or flow group should be written beside its caller's flow file
    /// instead of inside its caller's subdirectory.
    pub fn file_beside_caller(&self) -> bool {
        self.flow_file_options
            .as_deref()
            .map_or(false, |o| o.file_beside_caller)
    }

    /// Returns the explicit flow file / definition name if set on this flow node.
    pub fn flow_file_name(&self) -> Option<&str> {
        self.flow_file_options
            .as_deref()
            .and_then(|o| o.file_name.as_deref())
    }

    /// Returns true if a top-level flow should be omitted when both its `setup` and `execute`
    /// blocks are empty.
    pub fn omit_if_empty(&self) -> bool {
        self.flow_file_options
            .as_deref()
            .map_or(false, |o| o.omit_if_empty)
    }

    /// Returns the non-default flow-file options attached to this node, if any.
    pub fn flow_file_options(&self) -> Option<&FlowFileOptions> {
        self.flow_file_options.as_deref()
    }

    /// Attaches flow-file placement, naming, and empty-flow suppression options to a node.
    pub(crate) fn with_flow_file_options(mut self, options: FlowFileOptions) -> Node<T> {
        self.flow_file_options = if options.is_default() {
            None
        } else {
            Some(Box::new(options))
        };
        self
    }

    /// Returns `"<filename>:<lineno>"` if present, else `""`.
    pub fn meta_string(&self) -> String {
        if let Some(meta) = &self.meta {
            if let Some(f) = &meta.filename {
                let mut s = format!("{}", f);
                if let Some(l) = &meta.lineno {
                    s += &format!(":{}", l);
                }
                return s;
            }
        }
        "".to_string()
    }

    /// Returns a new node which is the output of the node processed by the given processor.
    /// Returning None means that the processor has decided that the node should be removed
    /// from the next stage AST.
    pub fn process(&self, processor: &mut dyn Processor<T>) -> Result<Option<Node<T>>> {
        self.process_(processor, Handler::OnNode, None)
    }

    /// Visits the node and its descendants with the processor's on_node handler, as process()
    /// does but without building a new AST, for a processor which only reads the AST, e.g. a
    /// validator. A node's children are visited, in order, when on_node returns
    /// ProcessChildren, UnwrapWithProcessedChildren or InlineWithProcessedChildren, whatever it
    /// returns is otherwise ignored. on_end_of_block and on_processed_node are not called.
    /// The traversal is iterative, so the depth of the AST is not limited by the stack.
    pub fn walk(&self, processor: &mut dyn Processor<T>) -> Result<()> {
        if Self::walk_descends(processor.on_node(self)?) {
            self.walk_children(processor)?;
        }
        Ok(())
    }

    /// Visits the node's children with walk()
    pub fn walk_children(&self, processor: &mut dyn Processor<T>) -> Result<()> {
        let mut stack = vec![self.children.iter()];
        while let Some(children) = stack.last_mut() {
            match children.next() {
                Some(child) => {
                    if Self::walk_descends(processor.on_node(child)?) {
                        stack.push(child.children.iter());
                    }
                }
                None => {
                    stack.pop();
                }
            }
        }
        Ok(())
    }

    /// Whether walk() visits the children of a node for the given on_node return
    fn walk_descends(r: Return<T>) -> bool {
        matches!(
            r,
            Return::ProcessChildren
                | Return::UnwrapWithProcessedChildren
                | Return::InlineWithProcessedChildren(_)
        )
    }

    /// Processes the given handler's return code for this node. When `first` is given, it is used as
    /// the handler's return for this node instead of calling the handler again.
    fn process_(
        &self,
        processor: &mut dyn Processor<T>,
        handler: Handler,
        mut first: Option<Return<T>>,
    ) -> Result<Option<Node<T>>> {
        let mut node = self;
        let mut open_nodes: Vec<(Node<T>, PostProcessAction)> = vec![];
        let mut to_be_processed: Vec<Vec<&Node<T>>> = vec![];

        loop {
            let r = match first.take() {
                Some(r) => r,
                None => match handler {
                    Handler::OnNode => processor.on_node(node)?,
                    Handler::OnEndOfBlock => processor.on_end_of_block(node)?,
                    Handler::OnProcessedNode => processor.on_processed_node(node)?,
                },
            };

            match r {
                // Terminal return codes
                Return::None => {
                    if matches!(handler, Handler::OnProcessedNode) {
                        return Ok(None);
                    }
                }
                Return::Unmodified => {
                    if matches!(handler, Handler::OnProcessedNode) {
                        return Ok(Some(node.clone()));
                    }
                    open_nodes.push((node.clone(), PostProcessAction::None));
                    to_be_processed.push(vec![]);
                }
                Return::Replace(node) => {
                    open_nodes.push((node, PostProcessAction::None));
                    to_be_processed.push(vec![]);
                }
                // We can't return multiple nodes from this function, so we return them
                // wrapped in a meta-node and the process_children method will identify
                // this and remove the wrapper to inline the contained nodes.
                Return::Unwrap => {
                    open_nodes.push((
                        Node::info(node.children.clone(), node.attrs.clone(), Info::Inline),
                        PostProcessAction::None,
                    ));
                    to_be_processed.push(vec![]);
                }
                Return::Inline(nodes) => {
                    open_nodes.push((
                        Node::info(
                            nodes.into_iter().map(|n| Box::new(n)).collect(),
                            node.attrs.clone(),
                            Info::Inline,
                        ),
                        PostProcessAction::None,
                    ));
                    to_be_processed.push(vec![]);
                }
                Return::InlineBoxed(nodes) => {
                    open_nodes.push((
                        Node::info(nodes, node.attrs.clone(), Info::Inline),
                        PostProcessAction::None,
                    ));
                    to_be_processed.push(vec![]);
                }
                Return::ReplaceChildren(nodes) => {
                    open_nodes.push((
                        node.replace_unboxed_children(nodes),
                        PostProcessAction::None,
                    ));
                    to_be_processed.push(vec![]);
                }

                // Child processing return codes
                Return::ProcessChildren => {
                    open_nodes.push((node.without_children(), PostProcessAction::None));
                    let mut children: Vec<&Node<T>> = vec![];
                    for child in &node.children {
                        children.push(child);
                    }
                    children.reverse();
                    to_be_processed.push(children);
                }

                Return::UnwrapWithProcessedChildren => {
                    open_nodes.push((node.without_children(), PostProcessAction::Unwrap));
                    let mut children: Vec<&Node<T>> = vec![];
                    for child in &node.children {
                        children.push(child);
                    }
                    children.reverse();
                    to_be_processed.push(children);
                }

                Return::InlineWithProcessedChildren(nodes) => {
                    open_nodes.push((
                        Node::info(
                            nodes.into_iter().map(|n| Box::new(n)).collect(),
                            node.attrs.clone(),
                            Info::Inline,
                        ),
                        PostProcessAction::None,
                    ));
                    let mut children: Vec<&Node<T>> = vec![];
                    for child in &node.children {
                        children.push(child);
                    }
                    children.reverse();
                    to_be_processed.push(children);
                }
            }

            loop {
                if !to_be_processed.is_empty() {
                    let last_group = to_be_processed.last_mut().unwrap();
                    if !last_group.is_empty() {
                        node = last_group.pop().unwrap();
                        break;
                    }
                    to_be_processed.pop();
                    // Just completed all the children of the last open node
                    let (mut node, action) = open_nodes.pop().unwrap();
                    match action {
                        PostProcessAction::None => {}
                        PostProcessAction::Unwrap => {
                            node = Node::info(node.children, node.attrs, Info::Inline);
                        }
                    }

                    if matches!(handler, Handler::OnNode) {
                        // Call the end of block handler, giving the processor a chance to do any
                        // internal clean up or inject some more nodes at the end
                        //
                        // This is being kept around for legacy compatibility, the on_processed_node handler
                        // is the preferred way to do this now.
                        if let Some(n) = self.process_(processor, Handler::OnEndOfBlock, None)? {
                            if matches!(n.info, Info::Inline) {
                                for c in n.children {
                                    node.add_child(*c);
                                }
                            } else {
                                node.add_child(n);
                            }
                        }

                        // Call the on_processed_node handler, giving the processor a chance to work on this
                        // node now that its children have been processed. An unmodified node is kept as
                        // it is, rather than cloned with all of its (already processed) descendants.
                        match processor.on_processed_node(&node)? {
                            Return::Unmodified => {}
                            r => {
                                match node.process_(processor, Handler::OnProcessedNode, Some(r))? {
                                    Some(n) => node = n,
                                    None => continue,
                                }
                            }
                        }
                    }

                    if open_nodes.is_empty() {
                        if matches!(node.info, Info::Inline) && node.children.len() == 1 {
                            return Ok(Some(*node.children.pop().unwrap()));
                        } else {
                            return Ok(Some(node));
                        }
                    } else {
                        let (parent, _) = open_nodes.last_mut().unwrap();
                        if matches!(node.info, Info::Inline) {
                            for c in node.children {
                                parent.add_child(*c);
                            }
                        } else {
                            parent.add_child(node);
                        }
                    }
                } else {
                    if open_nodes.is_empty() {
                        return Ok(None);
                    } else if open_nodes.len() == 1 {
                        return Ok(Some(open_nodes.pop().unwrap().0));
                    } else {
                        bail!(
                            "Internal error: open_nodes should be empty or have a single node left"
                        )
                    }
                }
            }
        }
    }

    /// Creates a new node which is used to pass information back to a caller, this is a hack to pass
    /// flow control information back when the return type is a Result<Option<Node<T>>>
    fn info(nodes: Vec<Box<Node<T>>>, example_attrs: T, info: Info) -> Node<T> {
        Node {
            // This example_attrs argument requirement is ugly, but required without significant
            // upstream changes. The attrs will be ignored downstream whenever inline = true and this
            // is purely to support this working with any type of Node.
            // Also this is an internal function and so we can live with it.
            attrs: example_attrs,
            info: info,
            list_form: false,
            whenever: false,
            unnamed: false,
            setup_ref_value: None,
            repeat: false,
            repeat_number: None,
            repeat_softbin: None,
            flow_call: None,
            flow_file_options: None,
            meta: None,
            children: nodes,
        }
    }

    pub fn to_string(&self) -> String {
        ToString::run(self)
    }

    /// Serializes the AST for import into Python
    pub fn to_pickle(&self) -> Vec<u8> {
        serde_pickle::to_vec(self, true).unwrap()
    }

    /// Writes the AST to the given file to allow it to be reviewed for debugging purposes
    pub fn to_file<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        let mut f = std::fs::File::create(path)?;
        writeln!(&mut f, "{:#?}", self)?;
        Ok(())
    }

    pub fn add_child(&mut self, node: Node<T>) {
        self.children.push(Box::new(node));
    }

    pub fn add_children(&mut self, nodes: Vec<Node<T>>) -> &Self {
        for n in nodes {
            self.add_child(n);
        }
        self
    }

    pub fn insert_child(&mut self, node: Node<T>, offset: usize) -> Result<()> {
        let len = self.children.len();
        if offset > len {
            bail!(
                "An offset of {} was given to insert a child into a node with only {} children",
                offset,
                len
            );
        }
        let index = self.children.len() - offset;
        self.children.insert(index, Box::new(node));
        Ok(())
    }

    /// Replace the child n - offset with the given node, use offset = 0 to
    /// replace the last child that was pushed.
    /// Fails if the node has no children or if the given offset is
    /// otherwise out of range.
    pub fn replace_child(&mut self, node: Node<T>, offset: usize) -> Result<()> {
        let len = self.children.len();
        if len == 0 {
            bail!("Attempted to replace a child in a node with no children");
        } else if offset > len - 1 {
            bail!(
                "An offset of {} was given to replace a child in a node with only {} children",
                offset,
                len
            );
        }
        let index = self.children.len() - 1 - offset;
        self.children.remove(index);
        self.children.insert(index, Box::new(node));
        Ok(())
    }

    /// Returns a copy of child n - offset, an offset of 0 means
    /// the last child that was pushed.
    /// Fails if the node has no children or if the given offset is
    /// otherwise out of range.
    pub fn get_child(&self, offset: usize) -> Result<Node<T>> {
        let len = self.children.len();
        if len == 0 {
            bail!("Attempted to get a child in a node with no children");
        } else if offset > len - 1 {
            bail!(
                "An offset of {} was given to get a child in a node with only {} children",
                offset,
                len
            );
        }
        let index = self.children.len() - 1 - offset;
        Ok(*self.children[index].clone())
    }

    /// Removes the child node at the given offset and returns it
    pub fn remove_child(&mut self, offset: usize) -> Result<Node<T>> {
        let len = self.children.len();
        if len == 0 {
            bail!("Attempted to remove a child in a node with no children");
        } else if offset > len - 1 {
            bail!(
                "An offset of {} was given to remove a child in a node with only {} children",
                offset,
                len
            );
        }
        Ok(*self.children.remove(offset))
    }

    pub fn depth(&self) -> usize {
        let mut depth = 0;
        for n in self.children.iter() {
            depth += n.depth();
        }
        depth
    }

    pub fn get_descendant(&self, offset: usize, depth: &mut usize) -> Option<Node<T>> {
        for n in self.children.iter().rev() {
            if let Some(node) = n.get_descendant(offset, depth) {
                return Some(node);
            }
        }
        if offset == *depth {
            Some(self.clone())
        } else {
            *depth += 1;
            None
        }
    }

    /// Returns a new node which is a copy of self with its children replaced
    /// by their processed counterparts.
    pub fn process_and_update_children(&self, processor: &mut dyn Processor<T>) -> Result<Node<T>> {
        if self.children.len() == 0 {
            return Ok(self.clone());
        }
        Ok(self.replace_children(self.process_and_box_children(processor)?))
    }

    /// Returns processed versions of the node's children, each wrapped in a Box
    pub fn process_and_box_children(
        &self,
        processor: &mut dyn Processor<T>,
    ) -> Result<Vec<Box<Node<T>>>> {
        let mut nodes: Vec<Box<Node<T>>> = Vec::new();
        for child in &self.children {
            if let Some(node) = child.process(processor)? {
                if matches!(node.info, Info::Inline) {
                    for c in node.children {
                        nodes.push(c);
                    }
                } else {
                    nodes.push(Box::new(node));
                }
            }
        }
        // Call the end of block handler, giving the processor a chance to do any
        // internal clean up or inject some more nodes at the end
        if let Some(node) = self.process_(processor, Handler::OnEndOfBlock, None)? {
            if matches!(node.info, Info::Inline) {
                for c in node.children {
                    nodes.push(c);
                }
            } else {
                nodes.push(Box::new(node));
            }
        }
        Ok(nodes)
    }

    /// Returns processed versions of the node's children
    pub fn process_children(&self, processor: &mut dyn Processor<T>) -> Result<Vec<Node<T>>> {
        let mut nodes: Vec<Node<T>> = Vec::new();
        for child in &self.children {
            if let Some(node) = child.process(processor)? {
                if matches!(node.info, Info::Inline) {
                    for c in node.children {
                        nodes.push(*c);
                    }
                } else {
                    nodes.push(node);
                }
            }
        }
        // Call the end of block handler, giving the processor a chance to do any
        // internal clean up or inject some more nodes at the end
        if let Some(node) = self.process_(processor, Handler::OnEndOfBlock, None)? {
            if matches!(node.info, Info::Inline) {
                for c in node.children {
                    nodes.push(*c);
                }
            } else {
                nodes.push(node);
            }
        }
        Ok(nodes)
    }

    /// Returns a new node which is a copy of self with its children removed
    pub fn without_children(&self) -> Node<T> {
        self.replace_children(vec![])
    }

    /// Returns a new node which is a copy of self with its children replaced
    /// by the given collection of nodes.
    pub fn replace_children(&self, nodes: Vec<Box<Node<T>>>) -> Node<T> {
        let new_node = Node {
            attrs: self.attrs.clone(),
            info: self.info,
            list_form: self.list_form,
            whenever: self.whenever,
            unnamed: self.unnamed,
            setup_ref_value: self.setup_ref_value.clone(),
            repeat: self.repeat,
            repeat_number: self.repeat_number,
            repeat_softbin: self.repeat_softbin,
            flow_call: self.flow_call.clone(),
            flow_file_options: self.flow_file_options.clone(),
            meta: self.meta.clone(),
            children: nodes,
        };
        new_node
    }

    /// Returns a new node which is a copy of self with its children replaced
    /// by the given collection of nodes.
    pub fn replace_unboxed_children(&self, nodes: Vec<Node<T>>) -> Node<T> {
        let new_node = Node {
            attrs: self.attrs.clone(),
            info: self.info,
            list_form: self.list_form,
            whenever: self.whenever,
            unnamed: self.unnamed,
            setup_ref_value: self.setup_ref_value.clone(),
            repeat: self.repeat,
            repeat_number: self.repeat_number,
            repeat_softbin: self.repeat_softbin,
            flow_call: self.flow_call.clone(),
            flow_file_options: self.flow_file_options.clone(),
            meta: self.meta.clone(),
            children: nodes.into_iter().map(|n| Box::new(n)).collect(),
        };
        new_node
    }

    /// Returns a new node which is a copy of self with its attrs replaced
    /// by the given attrs.
    pub fn replace_attrs(&self, attrs: T) -> Node<T> {
        let new_node = Node {
            attrs: attrs,
            info: self.info,
            list_form: self.list_form,
            whenever: self.whenever,
            unnamed: self.unnamed,
            setup_ref_value: self.setup_ref_value.clone(),
            repeat: self.repeat,
            repeat_number: self.repeat_number,
            repeat_softbin: self.repeat_softbin,
            flow_call: self.flow_call.clone(),
            flow_file_options: self.flow_file_options.clone(),
            meta: self.meta.clone(),
            children: self.children.clone(),
        };
        new_node
    }

    /// Ensures the the given node type is present in the nodes immediate children,
    /// inserting it if not
    pub fn ensure_node_present(&mut self, attrs: T) {
        if self.children.iter().any(|c| c.attrs == attrs) {
            return;
        }
        self.children.push(Box::new(Node::new(attrs)));
    }

    /// Returns a new node which is a copy of self with its components replaced by the given values
    pub fn updated(
        &self,
        attrs: Option<T>,
        children: Option<Vec<Box<Node<T>>>>,
        meta: Option<Meta>,
    ) -> Node<T> {
        Node {
            attrs: match attrs {
                Some(x) => x,
                None => self.attrs.clone(),
            },
            info: self.info,
            list_form: self.list_form,
            whenever: self.whenever,
            unnamed: self.unnamed,
            setup_ref_value: self.setup_ref_value.clone(),
            repeat: self.repeat,
            repeat_number: self.repeat_number,
            repeat_softbin: self.repeat_softbin,
            flow_call: self.flow_call.clone(),
            flow_file_options: self.flow_file_options.clone(),
            children: match children {
                Some(x) => x,
                None => self.children.clone(),
            },
            meta: match meta {
                Some(x) => Some(x),
                None => self.meta.clone(),
            },
        }
    }
}

impl Node<crate::prog_gen::PGM> {
    /// Returns the typed `SetupRefValue` attached to a `PGM::SetAttr` node, if any.
    pub fn setup_ref_value(&self) -> Option<&crate::prog_gen::SetupRefValue> {
        self.setup_ref_value.as_deref()
    }

    /// Returns a copy of this node carrying a typed `SetupRefValue` payload.
    pub fn with_setup_ref_value(mut self, value: crate::prog_gen::SetupRefValue) -> Self {
        self.setup_ref_value = Some(Box::new(value));
        self
    }
}

#[cfg(test)]
mod tests {
    use crate::ast::{Node, Processor, Return};
    use crate::Result;

    #[derive(Clone, PartialEq, Serialize, Debug)]
    enum T {
        Group(String),
        Leaf(i64),
    }

    impl std::fmt::Display for T {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{:?}", self)
        }
    }

    fn tree() -> Node<T> {
        node!(T::Group, "root".to_string() =>
            node!(T::Leaf, 1),
            node!(T::Group, "a".to_string() =>
                node!(T::Leaf, 2),
                node!(T::Group, "b".to_string() =>
                    node!(T::Leaf, 3),
                ),
            ),
            node!(T::Group, "skip".to_string() =>
                node!(T::Leaf, 4),
            ),
            node!(T::Group, "drop".to_string() =>
                node!(T::Leaf, 5),
            ),
        )
    }

    /// Records every handler call, doesn't descend into "skip" groups, drops "drop" groups once
    /// processed and renames "b" groups once processed
    #[derive(Default)]
    struct Recorder {
        on_node: Vec<String>,
        on_processed_node: Vec<String>,
    }

    impl Processor<T> for Recorder {
        fn on_node(&mut self, node: &Node<T>) -> Result<Return<T>> {
            self.on_node.push(node.attrs.to_string());
            Ok(match &node.attrs {
                T::Group(name) if name == "skip" => Return::Unmodified,
                _ => Return::ProcessChildren,
            })
        }

        fn on_processed_node(&mut self, node: &Node<T>) -> Result<Return<T>> {
            self.on_processed_node.push(node.attrs.to_string());
            Ok(match &node.attrs {
                T::Group(name) if name == "drop" => Return::None,
                T::Group(name) if name == "b" => {
                    Return::Replace(node.replace_attrs(T::Group("c".to_string())))
                }
                _ => Return::Unmodified,
            })
        }
    }

    #[test]
    fn processed_nodes_are_handled_once_and_kept_replaced_or_removed() -> Result<()> {
        let mut p = Recorder::default();
        let output = tree().process(&mut p)?.unwrap();
        let expected = node!(T::Group, "root".to_string() =>
            node!(T::Leaf, 1),
            node!(T::Group, "a".to_string() =>
                node!(T::Leaf, 2),
                node!(T::Group, "c".to_string() =>
                    node!(T::Leaf, 3),
                ),
            ),
            node!(T::Group, "skip".to_string() =>
                node!(T::Leaf, 4),
            ),
        );
        assert_eq!(output, expected);
        assert_eq!(
            p.on_processed_node,
            vec![
                "Leaf(1)",
                "Leaf(2)",
                "Leaf(3)",
                "Group(\"b\")",
                "Group(\"a\")",
                "Group(\"skip\")",
                "Leaf(5)",
                "Group(\"drop\")",
                "Group(\"root\")",
            ]
        );
        Ok(())
    }

    #[test]
    fn walk_visits_the_nodes_that_process_visits() -> Result<()> {
        let mut processed = Recorder::default();
        tree().process(&mut processed)?;
        let mut walked = Recorder::default();
        tree().walk(&mut walked)?;
        assert_eq!(walked.on_node, processed.on_node);
        assert!(!walked.on_node.contains(&"Leaf(4)".to_string()));
        assert!(walked.on_processed_node.is_empty());
        Ok(())
    }

    #[test]
    fn walk_is_not_limited_by_the_stack() -> Result<()> {
        let depth = 100_000;
        let mut deepest = node!(T::Leaf, 0);
        for _ in 0..depth {
            deepest = node!(T::Group, "g".to_string() => deepest);
        }
        // A thread with a small stack, a recursive walk overflows it
        let visited = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || -> Result<usize> {
                let mut p = Recorder::default();
                deepest.walk(&mut p)?;
                // Dropping the AST is recursive, keep it out of this thread
                std::mem::forget(deepest);
                Ok(p.on_node.len())
            })
            .unwrap()
            .join()
            .unwrap()?;
        assert_eq!(visited, depth + 1);
        Ok(())
    }

    #[test]
    fn node_serialization_preserves_setup_ref_payload_and_legacy_shape() -> Result<()> {
        use crate::prog_gen::{SetupRefValue, PGM};

        let legacy = node!(PGM::SetAttr, 1, "customRef".to_string(), None, false);
        let legacy_json = serde_json::to_value(&legacy)?;
        let legacy_obj = legacy_json.as_object().unwrap();
        assert_eq!(legacy_obj.len(), 4);
        assert!(legacy_obj.contains_key("attrs"));
        assert!(legacy_obj.contains_key("info"));
        assert!(legacy_obj.contains_key("meta"));
        assert!(legacy_obj.contains_key("children"));
        assert!(!legacy_obj.contains_key("setup_ref_value"));

        let typed = node!(PGM::SetAttr, 1, "customRef".to_string(), None, false)
            .with_setup_ref_value(SetupRefValue::setup_ref("pkg.AstValue")?);
        let typed_json = serde_json::to_value(&typed)?;
        let typed_obj = typed_json.as_object().unwrap();
        assert_eq!(typed_obj.len(), 5);
        assert_eq!(
            typed_obj.get("setup_ref_value"),
            Some(&serde_json::json!({ "Single": { "reference": "pkg.AstValue" } }))
        );
        Ok(())
    }
}
