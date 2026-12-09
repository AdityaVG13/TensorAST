use strict;
use warnings;

my @list = (3, 1, 2;
my @sorted = sort { $a <=> $b } @list;

if (scalar(@sorted) > 2 {
    print "more than two\n";
}

print join(', ', @sorted), "\n";
