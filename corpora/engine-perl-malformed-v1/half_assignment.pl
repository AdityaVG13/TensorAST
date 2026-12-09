use strict;
use warnings;

my %config = (
    name => 'demo',
    port => 8080,
);

my $host = ;
my $port = $config{port} +;

sub connect_to {
    my ($h, $p) = @_;
    return "$h:$p";
}

print connect_to($host, $port), "\n";
