while IFS= read -r line; do
    echo "entry: $line"
done < <(sort -u names.txt)
diff <(sort old.txt) <(sort new.txt) || true
