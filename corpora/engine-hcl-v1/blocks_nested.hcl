locals {
  policy = {
    Version = "2012-10-17"
    Statement = [
      {
        Effect   = "Allow"
        Action   = ["s3:GetObject"]
        Resource = "${aws_s3_bucket.logs.arn}/*"
      },
    ]
  }
}

resource "aws_iam_policy" "logs" {
  name   = "logs-policy"
  policy = jsonencode(local.policy)
}
