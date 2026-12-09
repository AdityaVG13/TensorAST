<?php
function counter(int $start): Closure {
    $value = $start;
    return function (int $step = 1) use (&$value): int {
        $value += $step;
        return $value;
    };
}
