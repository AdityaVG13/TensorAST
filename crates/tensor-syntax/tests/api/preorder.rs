//! Walk nodes without using the cursor whose preorder indices the tests check.
use tensor_syntax::Node;

pub(super) fn preorder_nodes(root: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let mut stack = vec![root];
    std::iter::from_fn(move || {
        let node = stack.pop()?;
        stack.extend(
            (0..node.child_count())
                .rev()
                .filter_map(|index| node.child(index)),
        );
        Some(node)
    })
}
