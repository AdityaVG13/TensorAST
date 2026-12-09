config <- list(host = "localhost", ports = c(8000L, 8001L), enabled = TRUE)
config$ports <- config$ports[config$ports > 8000L]
names(config) <- c("host", "ports", "enabled")
config[["enabled"]] && length(config$ports) > 0L
