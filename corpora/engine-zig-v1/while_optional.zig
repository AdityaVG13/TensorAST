const Node = struct { value: i32, next: ?*Node = null };
pub fn count(head: ?*Node) usize {
    var node = head;
    var result: usize = 0;
    while (node) |current| : (node = current.next) { result += 1; }
    return result;
}
