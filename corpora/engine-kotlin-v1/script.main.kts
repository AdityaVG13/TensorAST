#!/usr/bin/env kotlin

@file:DependsOn("com.github.ajalt.clikt:clikt-jvm:4.2.1")

import java.io.File

val dir = File(args.firstOrNull() ?: ".")
val files = dir.walkTopDown()
    .filter { it.isFile && it.extension == "kt" }
    .toList()

println("Found ${files.size} Kotlin files in ${dir.absolutePath}")

var totalLines = 0
for (f in files) {
    val lines = f.readLines()
    totalLines += lines.size
    val todos = lines.withIndex().filter { (_, line) -> "TODO" in line }
    if (todos.isNotEmpty()) {
        println("${f.name}:")
        todos.forEach { (i, line) -> println("  ${i + 1}: ${line.trim()}") }
    }
}

val average = if (files.isEmpty()) 0.0 else totalLines.toDouble() / files.size
println("Total: $totalLines lines, average %.1f".format(average))

fun report(name: String, count: Int) {
    println(name.padEnd(20) + count)
}

report("files", files.size); report("lines", totalLines)
