find . -type f -name '*.log' | sort | while IFS= read -r path; do
    count=$(wc -l < "$path")
    echo "$path: $count"
done
