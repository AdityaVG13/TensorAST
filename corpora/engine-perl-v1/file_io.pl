#!/usr/bin/perl
use strict;
use warnings;

my $input = shift @ARGV || 'input.txt';
my $output = 'output.txt';

open(my $in, '<', $input) or die "Cannot open $input: $!";
open(my $out, '>', $output) or die "Cannot write $output: $!";

my $lines = 0;
my %seen;

while (my $line = <$in>) {
    chomp $line;
    next if $line =~ /^#/;
    next unless length $line;
    $lines++;
    my ($key, $value) = split '=', $line, 2;
    $seen{$key}++;
    print $out "$key: $value\n";
}

close($in);
close($out);

print "Processed $lines lines\n";

foreach my $key (sort keys %seen) {
    printf "%-10s %d\n", $key, $seen{$key};
}

if (-e $output) {
    my $size = -s $output;
    print "Output size: $size bytes\n";
}

opendir(my $dh, '.') or die "Cannot open dir: $!";
my @files = grep { $_ !~ /^\./ } readdir($dh);
closedir($dh);

open(my $log, '>>', 'run.log') or warn "no log";
print {$log} "run complete\n";
close $log;
