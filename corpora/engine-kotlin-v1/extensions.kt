package com.example.ext

fun String.isPalindrome(): Boolean {
    val clean = this.lowercase().filter { it.isLetterOrDigit() }
    return clean == clean.reversed()
}

val String.wordCount: Int
    get() = trim().split(Regex("\\s+")).size

fun Int.clamp(min: Int, max: Int): Int = when {
    this < min -> min
    this > max -> max
    else -> this
}

infix fun Int.times(str: String) = str.repeat(this)

operator fun StringBuilder.plusAssign(s: String) {
    append(s)
}

fun <T> MutableList<T>.swap(i: Int, j: Int) {
    val tmp = this[i]
    this[i] = this[j]
    this[j] = tmp
}

fun Any?.describe(): String = this?.toString() ?: "nothing"

class Temperature(val celsius: Double) {
    val fahrenheit get() = celsius * 9 / 5 + 32
}

private fun helper() = 1
internal fun shared() = helper() + 1

tailrec fun gcd(a: Int, b: Int): Int = if (b == 0) a else gcd(b, a % b)

fun demo() {
    println("racecar".isPalindrome())
    println("a b  c".wordCount)
    println(15.clamp(0, 10))
    println(3 times "ab")
    val sb = StringBuilder()
    sb += "x"
    val list = mutableListOf(1, 2, 3)
    list.swap(0, 2)
    println(null.describe())
    println(Temperature(20.0).fahrenheit)
    println(gcd(12, 18) shl 1)
}
