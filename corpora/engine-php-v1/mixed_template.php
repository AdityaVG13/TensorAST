<!doctype html>
<html><body>
<?php $title = 'Workspace'; ?>
<h1><?= htmlspecialchars($title) ?></h1>
<?php foreach (['open', 'save'] as $command): ?>
<button><?= $command ?></button>
<?php endforeach; ?>
</body></html>
