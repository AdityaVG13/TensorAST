use strict;
use warnings;

sub render {
    my ($title, @rows) = @_;
    my $body = join "\n", map { "    <li>$_</li>" } @rows;
    my $html = <<~HTML;
        <h1>$title</h1>
        <ul>
        $body
        </ul>
        HTML
    return $html;
}

sub help_text {
    return <<~'TEXT';
        Commands:
          add NAME   add an item
          list       show all items
        TEXT
}

print render('Items', 'one', 'two');
print help_text();
