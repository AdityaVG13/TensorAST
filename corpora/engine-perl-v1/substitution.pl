use strict;
use warnings;

my $text = "  Hello World  ";

# Trim leading and trailing whitespace.
$text =~ s/^\s+//;
$text =~ s/\s+$//;

my $copy = $text;
$copy =~ s/World/Perl/;
$copy =~ s/o/0/g;

my $path = "/usr/local/bin";
$path =~ s{/usr/local}{/opt};
$path =~ s|/bin|/sbin|;
$path =~ s!/opt!/srv!g;

my $name = "john smith";
$name =~ s/(\w+)/\u$1/g;

my $upper = $text;
$upper =~ tr/a-z/A-Z/;

my $vowels = ($text =~ tr/aeiou//);
my $digits = "a1b2c3";
$digits =~ tr/0-9//d;

my $rot = "hello";
$rot =~ y/a-zA-Z/n-za-mN-ZA-M/;

my $csv = "a,b,,c";
$csv =~ s/,,/,/g;

my $html = "<b>bold</b>";
$html =~ s/<[^>]+>//g;

my $var = "x";
my $out = "value=x";
$out =~ s/$var/y/;

print "$text\n$copy\n$path\n$name\n$upper\n";
