package com.example.text

fun strings(name: String, items: List<String>) {
    val plain = "just a string"
    val escaped = "tab\there \"quoted\" back\\slash \u00e9"
    val dollar = "costs $ 5 and \$10"
    val simple = "Hello, $name!"
    val expr = "Count: ${items.size} items, first=${items.firstOrNull() ?: "none"}"
    val nested = "outer ${"inner $name"} end"
    val empty = ""
    val raw = """
        |SELECT *
        |FROM users
        |WHERE name = '$name'
        |  AND count > ${items.size}
    """.trimMargin()
    val json = """{"key": "value", "n": 1}"""
    val quotes = """she said "hi" and ""bye"" then left"""
    val trailing = """ends with quote""""
    val dollars = """price: $ 10, $5, ${'$'}name"""
    val emptyRaw = """"""
    println(plain + escaped + dollar + simple)
    println(expr.length)
    println(nested)
    println(empty.isEmpty())
    println(raw)
    println(json)
    println(quotes + trailing + dollars + emptyRaw)
}

fun template(user: User): String {
    return "User(${user.id}): ${user.name.uppercase()} <${user.email}>"
}

data class User(val id: Int, val name: String, val email: String)

fun chars() {
    val a = 'a'
    val quote = '\''
    val uni = '\u0041'
    val backslash = '\\'
    println("$a$quote$uni$backslash")
}
