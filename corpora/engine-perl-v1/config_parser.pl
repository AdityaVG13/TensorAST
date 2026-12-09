use strict;
use warnings;

# Parse a simple INI-style configuration file.
sub parse_config {
    my ($file) = @_;
    my %config;
    my $section = 'main';

    open(my $fh, '<', $file) or return;
    while (my $line = <$fh>) {
        chomp $line;
        $line =~ s/\s*[#;].*$//;
        next unless $line =~ /\S/;

        if ($line =~ /^\[(\w+)\]$/) {
            $section = lc $1;
            next;
        }

        if ($line =~ m/^\s*(\w+)\s*=\s*(.*?)\s*$/) {
            my ($key, $value) = ($1, $2);
            $value =~ s/^"(.*)"$/$1/;
            $config{$section}{$key} = $value;
        }
        else {
            warn "Bad line: $line\n";
        }
    }
    close $fh;
    return \%config;
}

sub get_value {
    my ($config, $section, $key, $default) = @_;
    return $default unless exists $config->{$section};
    return $config->{$section}{$key} // $default;
}

my $config = parse_config('app.ini') || {};
my $port = get_value($config, 'server', 'port', 8080);
my $host = get_value($config, 'server', 'host', 'localhost');

print "Listening on $host:$port\n";

for my $section (sort keys %{$config}) {
    print "[$section]\n";
    for my $key (sort keys %{ $config->{$section} }) {
        print "  $key = $config->{$section}{$key}\n";
    }
}
