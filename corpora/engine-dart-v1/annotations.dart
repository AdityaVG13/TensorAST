import 'package:meta/meta.dart';
import 'package:json_annotation/json_annotation.dart';

part 'annotations.g.dart';

class Route {
  final String path;
  final List<String> methods;
  const Route(this.path, {this.methods = const ['GET']});
}

const route = Route('/');

@JsonSerializable(explicitToJson: true, includeIfNull: false)
class User {
  @JsonKey(name: 'user_id')
  final int id;

  @JsonKey(defaultValue: 'anonymous')
  final String name;

  @Deprecated('Use email instead')
  final String? mail;

  User({required this.id, required this.name, this.mail});

  factory User.fromJson(Map<String, dynamic> json) => _$UserFromJson(json);

  Map<String, dynamic> toJson() => _$UserToJson(this);
}

@immutable
class Handler {
  @Route('/users', methods: ['GET', 'POST'])
  Future<String> users() async => 'users';

  @route
  String index() => 'index';

  @visibleForTesting
  @protected
  void reset() {}

  @pragma('vm:prefer-inline')
  int fast(int x) => x + 1;

  @override
  @mustCallSuper
  String toString() => 'Handler';
}

void main(@Deprecated('unused') List<String> args) {
  final u = User(id: 1, name: 'ann');
  print(u.toJson());
  print(Handler().index());
}
