import java.io.{File, FileNotFoundException}
import scala.io.Source

object Files {
  class ConfigError(msg: String) extends Exception(msg)

  def readLines(path: String): List[String] = {
    val src = Source.fromFile(path)
    try {
      src.getLines().toList
    } catch {
      case e: FileNotFoundException =>
        println(s"missing: ${e.getMessage}")
        Nil
      case e: Exception => throw new ConfigError(e.getMessage)
    } finally {
      src.close()
    }
  }

  def safeDivide(a: Int, b: Int): Either[String, Int] =
    if (b == 0) Left("division by zero") else Right(a / b)

  def parse(s: String): Option[Int] =
    try Some(s.toInt)
    catch { case _: NumberFormatException => None }

  def check(n: Int): Unit = {
    require(n >= 0, "negative")
    assert(n < 1000)
    if (n == 13) throw new IllegalArgumentException("unlucky")
  }
}
