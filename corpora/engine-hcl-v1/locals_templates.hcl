locals {
  name = "app-${var.env}"
  path = "/srv/${local.name}/bin"
  note = "cost: $5 per hour, end$"
  lit  = "price: $${literal}"
  pct  = "keep %%{literal}"
  cond = "%{ if var.enabled }on%{ else }off%{ endif }"
  loop = "%{ for x in var.list }${x}%{ endfor }"
}
