use strict;
use warnings;

sub greet {
    my ($who, $greeting) = @_;
    return "$greeting, $who!";
}

my $msg = greet('Ann',
my $other = greet('Bob', 'Hi');

print $msg, "\n";
print $other->
