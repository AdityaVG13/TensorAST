package com.example.model

import java.io.Serializable

open class Animal(val name: String, protected var age: Int) {
    open fun speak(): String = "..."

    override fun toString(): String {
        return "Animal(name=$name, age=$age)"
    }
}

class Dog(name: String, age: Int) : Animal(name, age), Serializable {
    override fun speak() = "Woof"

    fun birthday() {
        age += 1
    }
}

abstract class Shape {
    abstract val area: Double
    abstract fun draw()
}

class Circle(private val radius: Double) : Shape() {
    override val area: Double
        get() = Math.PI * radius * radius

    override fun draw() {
        println("Circle with radius $radius")
    }
}

class Counter {
    var count: Int = 0
        private set

    var label: String = ""
        get() = field.uppercase()
        set(value) {
            field = value.trim()
        }

    val isEmpty: Boolean
        get() = count == 0

    fun increment() {
        count++
    }
}

class Person constructor(val first: String, val last: String) {
    var nickname: String? = null

    constructor(full: String) : this(full.split(" ")[0], full.split(" ")[1])

    init {
        require(first.isNotEmpty()) { "first name required" }
    }

    fun fullName() = "$first $last"
}

interface Greeter {
    fun greet(who: String): String
    fun wave() {
        println("waves")
    }
}

class Polite : Greeter {
    override fun greet(who: String) = "Good day, $who"
}

class Box<T : Comparable<T>>(var value: T) {
    fun replace(other: T): T {
        val old = value
        value = other
        return old
    }
}

inner class Broken
