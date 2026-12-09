write_config() {
    cat <<EOF
[service]
root = "$HOME/work"
enabled = true
EOF
}
write_config > config.ini
