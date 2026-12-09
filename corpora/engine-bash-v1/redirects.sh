exec 3>build.log
echo "start" >&3
if command -v make >/dev/null 2>&1; then
    make all >&3 2>&1
fi
exec 3>&-
