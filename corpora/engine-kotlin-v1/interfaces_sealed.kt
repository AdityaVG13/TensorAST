package com.example.expr

sealed interface Expr {
    data class Num(val value: Double) : Expr
    data class Add(val left: Expr, val right: Expr) : Expr
    data class Mul(val left: Expr, val right: Expr) : Expr
    data class Neg(val inner: Expr) : Expr
    data object Zero : Expr
}

fun eval(e: Expr): Double = when (e) {
    is Expr.Num -> e.value
    is Expr.Add -> eval(e.left) + eval(e.right)
    is Expr.Mul -> eval(e.left) * eval(e.right)
    is Expr.Neg -> -eval(e.inner)
    Expr.Zero -> 0.0
}

fun show(e: Expr): String = when (e) {
    is Expr.Num -> e.value.toString()
    is Expr.Add -> "(${show(e.left)} + ${show(e.right)})"
    is Expr.Mul -> "${show(e.left)} * ${show(e.right)}"
    is Expr.Neg -> "-${show(e.inner)}"
    Expr.Zero -> "0"
}

fun interface Predicate<T> {
    fun test(value: T): Boolean
}

val isPositive = Predicate<Int> { it > 0 }

abstract class Node(val children: List<Node> = emptyList()) {
    open val depth: Int
        get() = 1 + (children.maxOfOrNull { it.depth } ?: 0)

    protected abstract fun label(): String

    fun render(indent: Int = 0): String = buildString {
        append(" ".repeat(indent))
        appendLine(label())
        children.forEach { append(it.render(indent + 2)) }
    }
}

class Leaf(private val text: String) : Node() {
    override fun label() = text
}

class Branch(private val name: String, vararg kids: Node) : Node(kids.toList()) {
    override fun label() = "$name/${children.size}"
}

fun main() {
    val tree = Branch("root", Leaf("a"), Branch("b", Leaf("c")))
    println(tree.render())
    println(eval(Expr.Add(Expr.Num(1.0), Expr.Neg(Expr.Num(2.0)))))
    println(isPositive.test(-1))
}
