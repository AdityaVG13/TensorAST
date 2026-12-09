<?php
function lines(string $path): Generator {
    $file = fopen($path, 'r');
    while (($line = fgets($file)) !== false) { yield trim($line); }
    fclose($file);
}
foreach (lines('items.txt') as $index => $line) { echo "$index: $line"; }
