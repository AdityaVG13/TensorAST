files=(src/*.rs tests/*.rs)
for file in "${files[@]}"; do
    [[ -f "$file" ]] || continue
    wc -l < "$file"
done
