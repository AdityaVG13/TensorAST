<?php
function normalize(array $names): array {
    $names = array_filter($names, fn(string $name): bool => $name !== '');
    return array_map(fn($name) => strtolower(trim($name)), $names);
}
print_r(normalize(['Alpha', ' beta ']));
