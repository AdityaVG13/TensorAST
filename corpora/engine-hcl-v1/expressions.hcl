locals {
  sum     = 1 + 2 * 3
  logic   = var.a && !var.b || var.c
  compare = var.a == 1 ? "one" : "other"
  list    = [for s in var.names : upper(s) if s != ""]
  object  = { for k, v in var.map : k => v if v != null }
  splat   = aws_instance.web[*].id
  call    = merge(local.tags, { Name = "web" })
  index   = var.list[0]
  attr    = data.aws_ami.latest.owner_id
}
