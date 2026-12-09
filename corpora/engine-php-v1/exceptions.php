<?php
function load(string $path): string {
    try {
        $value = file_get_contents($path);
        if ($value === false) throw new RuntimeException('read failed');
        return $value;
    } catch (RuntimeException $error) { return $error->getMessage(); }
    finally { error_log('load finished'); }
}
