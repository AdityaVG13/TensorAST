#!/usr/bin/perl
use strict;
use warnings;

my $user = 'alice';
my $home = "/home/$user";
my $plain = 'no $interpolation here';
my $escaped = 'it\'s a \backslash';
my $tab = "col1\tcol2\n";
my $dollar = "price: \$5 and \@list";

my $q1 = q{single {nested} braces};
my $q2 = q(parens);
my $q3 = q[brackets];
my $q4 = q/slashes/;
my $q5 = q!bang!;

my $qq1 = qq{Hello, $user!\n};
my $qq2 = qq(home is $home);
my $qq3 = qq/path: $home\/bin/;
my $qq4 = qq<angle $user>;

my $cmd = qx{ls -l $home};
my $sh = `date`;

my $joined = $user . ' at ' . $home;
my $repeat = '-' x 20;
my $len = length $joined;

print "$user lives in $home\n";
print 'Literal: ', $plain, "\n";
print "Length is $len\n";
print $repeat, "\n";

my $multi = "line one
line two
line three";

my $msg = sprintf("%s has %d items", $user, 3);
print "$msg\n";
