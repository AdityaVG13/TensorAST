<?php
function join_names(string $separator, string ...$names): string {
    return implode($separator, $names);
}
function identifier(int|string $value): string { return (string) $value; }
