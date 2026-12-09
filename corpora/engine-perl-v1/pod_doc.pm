package Text::Wrapper;

use strict;
use warnings;

=head1 NAME

Text::Wrapper - wrap text to a fixed width

=head1 SYNOPSIS

  use Text::Wrapper;
  my $w = Text::Wrapper->new(width => 40);
  print $w->wrap($text);

=cut

sub new {
    my ($class, %opts) = @_;
    my $self = { width => $opts{width} || 72 };
    return bless $self, $class;
}

=head2 wrap

Wraps the given text and returns it.

=cut

sub wrap {
    my ($self, $text) = @_;
    my $width = $self->{width};
    my @lines;
    my $current = '';
    foreach my $word (split /\s+/, $text) {
        if (length($current) + length($word) + 1 > $width) {
            push @lines, $current;
            $current = $word;
        }
        else {
            $current = $current ? "$current $word" : $word;
        }
    }
    push @lines, $current if length $current;
    return join("\n", @lines) . "\n";
}

1;

__END__

=head1 AUTHOR

Someone <someone@example.com>

=cut
