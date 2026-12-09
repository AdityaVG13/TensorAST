package com.example.basics

import scala.collection.mutable
import scala.util.{Try, Success, Failure}

object Basics {
  val answer: Int = 42
  var counter = 0
  lazy val names = List("alice", "bob", "carol")

  def add(x: Int, y: Int): Int = x + y

  def greet(name: String): String = s"Hello, $name!"

  def factorial(n: Int): BigInt =
    if (n <= 1) 1
    else n * factorial(n - 1)

  def main(args: Array[String]): Unit = {
    println(add(1, 2))
    counter += 1
    val doubled = names.map(_.length * 2)
    for (n <- names if n.startsWith("a")) println(n)
    while (counter < 10) {
      counter = counter + 1
    }
    Try(args(0).toInt) match {
      case Success(v) => println(v)
      case Failure(e) => println(e.getMessage)
    }
  }
}
