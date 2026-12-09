///|
/// Attributes, async functions, defer and external bindings.
#deprecated("use run_all instead")
pub fn run_one(task : Task) -> Unit {
  task.run()
}

///|
pub(all) struct Task {
  name : String
  priority : Int
  run : () -> Unit
}

///|
#inline
fn Task::cmp_priority(self : Task, other : Task) -> Int {
  other.priority - self.priority
}

///|
pub async fn run_all(tasks : Array[Task]) -> Unit {
  tasks.sort_by(fn(a, b) { a.cmp_priority(b) })
  for t in tasks {
    defer println("finished \{t.name}")
    (t.run)()
  }
}

///|
extern "js" fn now_ms() -> Double =
  #|() => Date.now()

///|
fn now_wasm() -> Int = "spectest" "now"

///|
fn timed(label : String, f : () -> Unit) -> Unit {
  let start = now_ms()
  f()
  let elapsed = now_ms() - start
  println("\{label}: \{elapsed}ms")
}

///|
fn schedule(names : Array[String]) -> Array[Task] {
  names.mapi(fn(i, n) {
    { name: n, priority: i, run: fn() { println(n) } }
  })
}

///|
priv struct Counter {
  mut value : Int
}

///|
fn Counter::tick(self : Counter) -> Int {
  self.value += 1
  self.value
}

///|
fn with_resource(f : (String) -> Unit) -> Unit {
  let r = "handle"
  defer {
    println("closing")
  }
  f(r)
}

///|
test "tasks" {
  let tasks = schedule(["a", "b", "c"])
  assert_eq(tasks.length(), 3)
  assert_eq(tasks[2].priority, 2)
  let c = Counter::{ value: 0 }
  let _ = c.tick()
  assert_eq(c.tick(), 2)
  with_resource(fn(h) { assert_eq(h, "handle") })
}
