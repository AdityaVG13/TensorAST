package com.example.basics

import kotlin.math.max
import kotlin.collections.*
import java.util.List as JList

/**
 * Basic declarations and expressions.
 */
const val GREETING = "Hello"
val pi = 3.14159
var counter: Int = 0

fun add(a: Int, b: Int): Int {
    return a + b
}

fun multiply(a: Int, b: Int) = a * b

fun maxOf3(a: Int, b: Int, c: Int): Int = max(max(a, b), c)

fun describe(x: Any?): String {
    if (x == null) return "null"
    val s = if (x is String) "string of ${x.length}" else "other"
    return s
}

fun loops() {
    for (i in 0 until 10) {
        counter += i
    }
    for (i in 10 downTo 0 step 2) println(i)
    var n = 5
    while (n > 0) {
        n--
    }
    do {
        n++
    } while (n < 3)
    val range = 1..100
    val half = 1..<50
    if (5 in range && 7 !in half) {
        println("yes")
    }
}

fun main(args: Array<String>) {
    val total = add(1, 2) + multiply(3, 4)
    println("$GREETING, total = $total")
    val flag = total > 10 || total < -3 && !args.isEmpty()
    val bits = 0xFF and 0x0F or 0b1010
    val long = 1_000_000L
    val f = 2.5f
    val ch = 'c'
    val esc = '\n'
    counter = counter * 2 % 7
    println(describe(flag))
    loops()
}
