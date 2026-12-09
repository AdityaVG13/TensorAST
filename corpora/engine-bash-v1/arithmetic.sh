limit=8
total=0
for ((i = 0; i < limit; i++)); do
    ((total += i * 2))
done
echo "total=$total"
