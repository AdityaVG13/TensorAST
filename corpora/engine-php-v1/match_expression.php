<?php
function status(int $code): string {
    return match ($code) {
        200, 201 => 'ok',
        404 => 'missing',
        default => 'error:' . $code,
    };
}
