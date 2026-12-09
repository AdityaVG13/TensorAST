<?php
function page(string $title): string {
    return <<<HTML
<section>
  <h1>$title</h1>
</section>
HTML;
}
