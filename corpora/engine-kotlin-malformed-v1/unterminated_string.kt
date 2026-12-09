package demo

fun main() {
    val s = "unterminated ${1 + 2}
    println(s)
    val t = """raw $s
    println(t)
}
