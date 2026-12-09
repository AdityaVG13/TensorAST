while IFS=: read -r key value; do
    [[ "${key:0:1}" == '#' ]] && continue
    [[ -n "$key" ]] && echo "$key => $value"
done < settings.conf
