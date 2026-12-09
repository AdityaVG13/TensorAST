use strict;
use warnings;

my $text = "abc def";
$text =~ s/abc/xyz;
print "$text\n";

if ($text =~ m{def) {
    print "found\n";
}

my $list = qw(a b c;
print "end\n";
