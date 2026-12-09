declare -A ports=([http]=80 [https]=443)
for protocol in "${!ports[@]}"; do
    echo "$protocol=${ports[$protocol]}"
done
ports[editor]=8080
