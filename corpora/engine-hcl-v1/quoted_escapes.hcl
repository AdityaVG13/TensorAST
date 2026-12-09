locals {
  quote     = "value with \"quotes\" inside"
  backslash = "path\\to\\file"
  tab       = "a\tb"
  multi     = "first ${var.one} second ${var.two} third"
  adjacent  = "${var.a}${var.b}${var.c}"
  bare      = ""
}
