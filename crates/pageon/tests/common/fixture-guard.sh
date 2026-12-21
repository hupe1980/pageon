# Test only. The session restricts destinations to the loopback fixture.
while read -r line; do
    id=$(printf '%s' "$line" | sed 's/^{"id":\([0-9]*\).*/\1/')
    printf '{"id":%s,"verdict":"allow"}\n' "$id"
done
