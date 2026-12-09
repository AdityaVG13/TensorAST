object Strings {
  val plain = "hello world"
  val escaped = "tab\there\nnewline \"quoted\""
  val name = "Scala"
  val version = 3
  val interp = s"Language: $name version ${version + 0}"
  val formatted = f"$version%2d items"
  val raw = raw"C:\path\to\$name"
  val multi = """This is
    |a multi-line
    |string""".stripMargin
  val multiInterp = s"""Name: $name
    |Next: ${version + 1}""".stripMargin
  val dollar = s"cost: $$100"
  val empty = ""
  val ch = 'x'
  val nl = '\n'
  val sym = "unicode: \u00e9"
  def show(xs: Seq[Int]) = s"items(${xs.mkString(", ")})"
}
