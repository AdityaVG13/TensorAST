# Identifier labels, comments and calls the hcl tree corpus does not reach.
// A block with no label defines nothing.
locals {
  base = upper(var.name)
}

/* Bare identifier labels: the last one names the block. */
service api {
  port = local.ports[0]
}

pipeline build "release" deploy {
  steps = [for s in var.steps : s.name]
}
