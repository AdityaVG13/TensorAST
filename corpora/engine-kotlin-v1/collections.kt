package com.example.collections

data class Order(val id: Int, val customer: String, val total: Double, val tags: Set<String>)

class OrderBook {
    private val orders = mutableListOf<Order>()
    private val byCustomer = hashMapOf<String, MutableList<Order>>()

    fun add(order: Order) {
        orders += order
        byCustomer.getOrPut(order.customer) { mutableListOf() }.add(order)
    }

    fun totals(): Map<String, Double> =
        orders.groupBy { it.customer }
            .mapValues { (_, list) -> list.sumOf { it.total } }

    fun top(n: Int = 3): List<Order> = orders
        .sortedByDescending { it.total }
        .take(n)

    fun tagged(tag: String) = orders.filter { tag in it.tags }

    operator fun contains(id: Int): Boolean = orders.any { it.id == id }

    operator fun get(index: Int): Order = orders[index]
}

fun build() {
    val book = OrderBook()
    book.add(Order(1, "ann", 10.5, setOf("new")))
    book.add(Order(2, "bob", 99.0, setOf("vip", "new")))
    val arr = arrayOf(1, 2, 3)
    val ints = intArrayOf(4, 5, 6)
    val matrix = Array(3) { row -> IntArray(3) { col -> row * col } }
    matrix[1][2] = 7
    val map = mapOf("a" to 1, "b" to 2)
    val (k, v) = map.entries.first()
    val seq = generateSequence(1) { it * 2 }.takeWhile { it < 100 }.toList()
    val chunked = (1..10).chunked(3).map { it.sum() }
    val unique = listOf(1, 1, 2).distinct()
    val m = buildMap {
        put("x", 1)
        put("y", 2)
    }
    println("${1 in book} ${book[0]} ${arr.size} ${ints.sum()} $k=$v")
    println(seq + chunked + unique + m.keys)
    for ((index, value) in arr.withIndex()) {
        println("$index:$value")
    }
}
