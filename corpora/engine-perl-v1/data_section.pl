#!/usr/bin/perl
use strict;
use warnings;

my %scores;

while (my $line = <DATA>) {
    chomp $line;
    next if $line =~ /^\s*(#|$)/;
    my ($name, $score) = split /\s*,\s*/, $line;
    $scores{$name} = $score;
}

my @ranked = sort { $scores{$b} <=> $scores{$a} } keys %scores;

my $rank = 1;
for my $name (@ranked) {
    printf "%2d. %-8s %3d\n", $rank++, $name, $scores{$name};
}

my $avg = 0;
$avg += $_ for values %scores;
$avg /= scalar(keys %scores) if %scores;
print "Average: $avg\n";

__DATA__
# name, score
alice, 90
bob, 72
carol, 85

dave, 64
