/*
 * Copyright header.
 * /* nested comment */ still inside
 */
package com.example.comments // trailing package comment

// Single line comment
import kotlin.random.Random /* inline block */

/**
 * KDoc for the function.
 * @param x the input
 * @return doubled value
 */
fun doubled(x: Int): Int = x * 2 // trailing

fun calc(a: Int, /* inline param comment */ b: Int): Int {
    // leading comment in block
    val c = a + /* middle */ b
    /* block before statement */ val d = c * 2
    val e = d
        // comment between chained calls
        .plus(1)
        /* block between */
        .minus(2)
    return e // return comment
}

class Commented {
    // member comment
    val x = 1 // after member

    /* block in class */
    fun f() {} /* after fun */

    // last comment
}

fun random(): Int {
    val r = Random.nextInt() /* trailing block */
    return r
    // after return
}
