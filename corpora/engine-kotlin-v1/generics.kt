package com.example.generics

interface Source<out T> {
    fun next(): T
}

interface Sink<in T> {
    fun put(item: T)
}

class Stack<E> : Iterable<E> {
    private val elements = ArrayList<E>()

    fun push(e: E) = elements.add(e)

    fun pop(): E? = if (elements.isEmpty()) null else elements.removeAt(elements.size - 1)

    override fun iterator(): Iterator<E> = elements.iterator()
}

fun <T : Comparable<T>> maxOf(list: List<T>): T? {
    var best: T? = null
    for (x in list) {
        if (best == null || x > best) best = x
    }
    return best
}

fun <K, V> Map<K, V>.invert(): Map<V, K> where K : Any, V : Any =
    entries.associate { (k, v) -> v to k }

fun copy(from: Array<out Any>, to: Array<in Any>) {
    for (i in from.indices) to[i] = from[i]
}

fun star(list: List<*>): Int = list.size

typealias StringMap<V> = Map<String, V>
typealias Handler = (Int) -> Unit

fun process(map: StringMap<Int>, handler: Handler) {
    map.values.forEach(handler)
}

class Pair2<A, B>(val first: A, val second: B) {
    fun swap(): Pair2<B, A> = Pair2(second, first)
}

fun casts(x: Any) {
    val s = x as String
    val maybe = x as? Int
    val list = listOf<Map<String, List<Int>>>()
    val nullable: List<String?>? = null
    println("$s $maybe $list $nullable")
}
