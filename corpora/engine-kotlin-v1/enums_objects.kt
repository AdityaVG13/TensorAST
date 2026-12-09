package com.example.enums

enum class Direction {
    NORTH, SOUTH, EAST, WEST
}

enum class Color(val rgb: Int) {
    RED(0xFF0000),
    GREEN(0x00FF00),
    BLUE(0x0000FF);

    fun hex(): String = "#" + rgb.toString(16).padStart(6, '0')

    companion object {
        fun fromRgb(rgb: Int): Color? = values().find { it.rgb == rgb }
    }
}

enum class Op {
    PLUS {
        override fun apply(a: Int, b: Int) = a + b
    },
    MINUS {
        override fun apply(a: Int, b: Int) = a - b
    };

    abstract fun apply(a: Int, b: Int): Int
}

object Registry {
    private val items = mutableMapOf<String, Any>()

    fun register(key: String, value: Any) {
        items[key] = value
    }

    operator fun get(key: String): Any? = items[key]
}

class Config private constructor(val name: String) {
    companion object Factory {
        const val DEFAULT = "default"
        @JvmStatic
        fun create(): Config = Config(DEFAULT)
    }
}

val listener = object : Runnable {
    override fun run() {
        println("running")
    }
}

fun use() {
    Registry.register("a", 1)
    val v = Registry["a"]
    val c = Config.create()
    val d = Direction.valueOf("NORTH")
    println("$v ${c.name} $d ${Color.RED.hex()} ${Op.PLUS.apply(1, 2)}")
    when (d) {
        Direction.NORTH, Direction.SOUTH -> println("vertical")
        else -> println("horizontal")
    }
}
