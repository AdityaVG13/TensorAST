///|
pub struct Config {
  name : String
  level : Int


///|
fn Config::describe(self : Config) -> String {
  if self.level > 3 {
    "high: \{self.name}"
  } else {
    "low"
}

///|
fn main_loop(cfg : Config) -> Unit {
  for i in 0..<cfg.level {
    match i {
      0 => println("start")
      _ => println(cfg.describe())
  }
}
