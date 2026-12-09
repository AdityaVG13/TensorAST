@file:JvmName("Annotations")
@file:Suppress("unused", "UNCHECKED_CAST")

package com.example.annotations

import kotlin.annotation.AnnotationRetention.RUNTIME

@Target(AnnotationTarget.CLASS, AnnotationTarget.FUNCTION)
@Retention(RUNTIME)
annotation class Route(val path: String, val method: String = "GET")

annotation class Marker

@Route("/users", method = "POST")
class UserController @Inject constructor(private val service: Service) {

    @Marker
    @Route(path = "/list")
    fun list(): List<String> = service.all()

    @Deprecated("use list", ReplaceWith("list()"))
    fun old() = list()

    @get:JvmName("isReady")
    val ready: Boolean = true

    @Volatile
    private var state = 0

    fun annotatedParam(@Suppress("x") value: Int) {
        @Suppress("UNUSED_VARIABLE")
        val local = value
    }
}

interface Service {
    fun all(): List<String>
}

annotation class Inject

@JvmInline
value class Password(private val s: String)

data class Point(val x: Int, val y: Int) {
    operator fun plus(other: Point) = Point(x + other.x, y + other.y)
}

fun test() {
    val p = Point(1, 2) + Point(3, 4)
    val (a, b) = p
    println("$a $b")
}
