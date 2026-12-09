/*
 * Licensed under the Apache License.
 * /* nested comment */ still a comment
 */
package docs

/** A documented class.
  *
  * @param x the value
  */
class Documented(x: Int) {
  // single line comment
  def value: Int = x // trailing comment

  /* inline block */ def twice: Int = x * 2

  /**
   * Computes something.
   * @return the result
   */
  def compute(): Int = {
    // TODO: optimize
    val y = x + 1 /* mid-expression */ + 2
    y
  }
}
// final comment
