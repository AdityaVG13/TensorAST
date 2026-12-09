<?php
function owner(?object $session): string {
    return $session?->user?->name ?? 'anonymous';
}
$settings = ['mode' => 'read'];
$settings['limit'] ??= 8;
