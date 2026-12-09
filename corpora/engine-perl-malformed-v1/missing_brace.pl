use strict;
use warnings;

sub process {
    my @items = @_;
    foreach my $item (@items) {
        if ($item =~ /^\d+$/) {
            print "number: $item\n";
        else {
            print "word: $item\n";
        }
    }
    return scalar @items;
}

my $n = process(qw(a 1 b 2));
print "processed $n\n";
