<?php
function total(array $values): int {
    $result = 0;
    foreach ($values as $value) {
        switch ($value) { case 0: continue 2; default: $result += $value; }
    }
    return $result;
}
