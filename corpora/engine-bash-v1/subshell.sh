(
    cd "${WORKSPACE:-.}" || exit 1
    pwd
    ls -a
) > workspace.list
status=$?
echo "status: $status"
