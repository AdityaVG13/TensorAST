/*
 * Copyright (c) 2024. All rights reserved.
 * Licensed under the BSD license.
 */

library comments_demo;

/// A documented class.
///
/// Uses [List] and [Map] internally.
class Documented {
  /** Old-style doc comment on a field. */
  final int value;

  /* plain block comment */ Documented(this.value);

  /**
   * Multi-line doc comment.
   *
   * /* nested block inside doc */ still doc
   */
  int twice() => value * 2; // trailing line comment

  /* outer /* inner /* deepest */ inner */ outer */
  int thrice() {
    // a line comment
    return value /* inline */ * 3;
  }

  /**/
  void empty() {}

  /***/
  void stars() {}

  /*** extra stars ***/
  void moreStars() {}
}

//
// Empty line comments above and below.
//
void main() {
  final d = Documented(7); /* after statement */
  print(d.twice()); // 14
  print(d.thrice()); /// doc-like trailing comment
  /* a block
     spanning lines */
  d.empty();
  d.stars();
  d.moreStars();
}
