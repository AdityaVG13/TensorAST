package My::Counter;

use strict;
use warnings;

our $VERSION = '0.01';

# Construct a new counter object.
sub new {
    my ($class, %args) = @_;
    my $self = {
        name  => $args{name} || 'default',
        count => 0,
        step  => $args{step} // 1,
    };
    return bless $self, $class;
}

sub name {
    my $self = shift;
    return $self->{name};
}

sub increment {
    my ($self, $by) = @_;
    $by = $self->{step} unless defined $by;
    $self->{count} += $by;
    return $self->{count};
}

sub reset {
    my $self = shift;
    $self->{count} = 0;
    return;
}

sub describe {
    my $self = shift;
    my $name = $self->{name};
    my $count = $self->{count};
    return "Counter $name is at $count";
}

sub is_zero {
    my $self = shift;
    return $self->{count} == 0 ? 1 : 0;
}

1;
