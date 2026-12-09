package com.example.flow

sealed class Result {
    data class Ok(val value: Int) : Result()
    data class Err(val message: String) : Result()
    object Pending : Result()
}

fun classify(x: Int): String = when {
    x < 0 -> "negative"
    x == 0 -> "zero"
    x in 1..9 -> "small"
    else -> "large"
}

fun handle(r: Result): String {
    return when (r) {
        is Result.Ok -> "ok ${r.value}"
        is Result.Err -> {
            log(r.message)
            "error"
        }
        Result.Pending -> "pending"
    }
}

fun kind(obj: Any) = when (obj) {
    1, 2, 3 -> "few"
    is String -> "string"
    !is Number -> "not a number"
    in listOf(10, 20) -> "listed"
    !in 0..100 -> "out of range"
    else -> "unknown"
}

fun parse(s: String): Int? {
    return try {
        s.toInt()
    } catch (e: NumberFormatException) {
        null
    } finally {
        println("parsed $s")
    }
}

fun labeled() {
    outer@ for (i in 1..3) {
        for (j in 1..3) {
            if (j == 2) continue@outer
            if (i == 3) break@outer
            println("$i $j")
        }
    }
    listOf(1, 2, 3).forEach inner@{
        if (it == 2) return@inner
        println(it)
    }
}

fun elvis(name: String?): Int {
    val len = name?.length ?: return -1
    val upper = name!!.uppercase()
    if (upper.isEmpty())
        throw IllegalStateException("empty")
    else if (len > 10) {
        return 10
    } else
        return len
}

fun log(msg: String) = println(msg)

fun ifChain(a: Int, b: Int): Int {
    val m = if (a > b) {
        a
    } else {
        b
    }
    return m
}
