fit <- lm(mpg ~ wt + factor(cyl), data = mtcars)
coefficients <- coef(fit)
predicted <- predict(fit, newdata = head(mtcars))
list(coefficients = coefficients, predicted = predicted)
