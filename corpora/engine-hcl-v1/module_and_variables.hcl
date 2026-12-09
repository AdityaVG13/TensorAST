variable "instances" {
  type    = number
  default = 2
}

module "network" {
  source      = "./modules/network"
  cidr        = "10.0.0.0/16"
  azs         = ["us-east-1a", "us-east-1b"]
  enable_dns  = true
}

output "ids" {
  value       = aws_instance.web[*].id
  description = "Instance identifiers"
}
