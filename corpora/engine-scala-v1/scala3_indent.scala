package app

enum Planet(mass: Double, radius: Double):
  case Mercury extends Planet(3.303e+23, 2.4397e6)
  case Earth extends Planet(5.976e+24, 6.37814e6)

  def surfaceGravity: Double = 6.67300e-11 * mass / (radius * radius)
end Planet

trait Greeter:
  def greet(name: String): String

class Polite extends Greeter:
  def greet(name: String): String =
    val prefix = "Dear"
    s"$prefix $name"

object Main:
  def classify(n: Int): String =
    if n < 0 then "negative"
    else if n == 0 then "zero"
    else "positive"

  def loop(): Unit =
    var i = 0
    while i < 3 do
      println(i)
      i += 1

  @main def run(): Unit =
    val p = Polite()
    println(p.greet("world"))
    for x <- List(1, 2, 3) do println(classify(x))
end Main
