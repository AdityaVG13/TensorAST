package com.example.delegation

import kotlin.properties.Delegates
import kotlin.reflect.KProperty

interface Base {
    fun print()
}

class BaseImpl(val x: Int) : Base {
    override fun print() {
        print(x)
    }
}

class Derived(b: Base) : Base by b

class Settings {
    val lazyValue: String by lazy {
        println("computed!")
        "Hello"
    }

    var observed: String by Delegates.observable("<none>") { prop, old, new ->
        println("${prop.name}: $old -> $new")
    }

    var positive: Int by Delegates.vetoable(0) { _, _, new ->
        new >= 0
    }

    lateinit var late: String
}

class Delegate {
    operator fun getValue(thisRef: Any?, property: KProperty<*>): String {
        return "$thisRef, thank you for delegating '${property.name}' to me!"
    }

    operator fun setValue(thisRef: Any?, property: KProperty<*>, value: String) {
        println("$value has been assigned to '${property.name}' in $thisRef.")
    }
}

class Example {
    var p: String by Delegate()
    private val map = mutableMapOf<String, Any?>()
    val name: String by map
}

fun main() {
    val b = BaseImpl(10)
    Derived(b).print()
    val s = Settings()
    s.observed = "first"
    s.positive = -1
    println(s.lazyValue)
}
