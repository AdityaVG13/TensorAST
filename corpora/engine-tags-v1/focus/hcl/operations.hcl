# Operators, splats and expansions; an operand's traversal can sit outside its operation.
locals {
  total   = var.base - local.offset / 2 % 4
  checked = var.min < local.n || var.min <= 2 || -var.max > 3 || !var.ok
  bounds  = var.lo >= 0 && var.hi > var.lo
  ids     = aws_instance.web.*.id
  names   = { for k, v in var.tags : v => k... }
  merged  = merge(var.maps...)
  first   = var.list.0
}
