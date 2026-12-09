package com.example.functional

fun <T, R> List<T>.mapAll(transform: (T) -> R): List<R> {
    val result = mutableListOf<R>()
    for (item in this) result.add(transform(item))
    return result
}

fun operations() {
    val numbers = listOf(1, 2, 3, 4, 5, 6)
    val doubled = numbers.map { it * 2 }
    val evens = numbers.filter { n -> n % 2 == 0 }
    val sum = numbers.fold(0) { acc, n -> acc + n }
    val pairs = numbers.zip(doubled) { a, b -> a to b }
    val grouped = numbers
        .filter { it > 1 }
        .groupBy { if (it % 2 == 0) "even" else "odd" }
        .mapValues { (_, v) -> v.size }
    val sorted = numbers.sortedWith(compareBy({ -it }, { it.toString() }))
    val first = numbers.firstOrNull { it > 3 }
        ?.let { it * 10 }
        ?: 0
    val ref = numbers.map(Int::toString)
    val ctor = ::User
    val anon = fun(x: Int): Int { return x + 1 }
    val typed: (Int, Int) -> Int = { a, b -> a * b }
    val nullableFn: ((String) -> Unit)? = null
    val suspendFn: suspend () -> Unit = {}
    run {
        println(sum)
        println(evens)
    }
    with(StringBuilder()) {
        append("a")
        append("b")
        toString()
    }
    numbers.forEachIndexed { index, value ->
        println("$index -> $value")
    }
    println(pairs + grouped + sorted + first + ref)
    nullableFn?.invoke("x")
    println(anon(typed(2, 3)))
}

class User(val name: String)

inline fun <reified T> isType(value: Any): Boolean = value is T

fun higher(block: () -> Unit) = block()

fun usage() {
    higher {
        println("called")
    }
    higher() { println("again") }
    val apply = User("x").apply {
        println(name)
    }.also { println(it) }
}
