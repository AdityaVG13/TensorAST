use strict;
use warnings;

sub risky {
    my $n = shift;
    die "negative value: $n\n" if $n < 0;
    return sqrt($n);
}

my $result = eval { risky(-4) };
if ($@) {
    chomp(my $err = $@);
    warn "Caught error: $err\n";
}

my $ok = eval {
    risky(16);
    1;
};
print "ok\n" if $ok;

local $@;
eval {
    open(my $fh, '<', '/no/such/file') or die "open failed: $!";
    close $fh;
};
print "error: $@" if $@;

sub with_retry {
    my ($code, $tries) = @_;
    for my $attempt (1 .. $tries) {
        my $value = eval { $code->() };
        return $value unless $@;
        print "attempt $attempt failed\n";
    }
    die "all $tries attempts failed\n";
}

my $calls = 0;
my $value = with_retry(sub {
    $calls++;
    die "not yet\n" if $calls < 3;
    return 42;
}, 5);
print "got $value after $calls calls\n";

$SIG{__WARN__} = sub { print STDERR "WARN: $_[0]" };
warn "custom warning\n";
