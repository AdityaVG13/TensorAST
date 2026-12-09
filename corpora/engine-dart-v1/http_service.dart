library http_service;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

export 'src/models.dart' hide InternalModel;

/// Simple REST client with retries.
class ApiClient {
  ApiClient(this.baseUrl, {HttpClient? client, this.retries = 3})
      : _client = client ?? HttpClient();

  final Uri baseUrl;
  final int retries;
  final HttpClient _client;
  static const _jsonType = 'application/json; charset=utf-8';

  Future<Map<String, Object?>> getJson(String path,
      {Map<String, String> query = const {}}) async {
    final uri = baseUrl.replace(path: path, queryParameters: query);
    for (var attempt = 1;; attempt++) {
      try {
        final request = await _client.getUrl(uri);
        request.headers.set(HttpHeaders.acceptHeader, _jsonType);
        final response = await request.close().timeout(const Duration(seconds: 5));
        final body = await response.transform(utf8.decoder).join();
        if (response.statusCode != HttpStatus.ok) {
          throw HttpException('GET $uri failed: ${response.statusCode}', uri: uri);
        }
        return jsonDecode(body) as Map<String, Object?>;
      } on TimeoutException {
        if (attempt >= retries) rethrow;
        await Future<void>.delayed(Duration(milliseconds: 100 * attempt));
      }
    }
  }

  Future<void> postJson(String path, Object payload) async {
    final request = await _client.postUrl(baseUrl.resolve(path));
    request.headers.contentType = ContentType.json;
    request.write(jsonEncode(payload));
    final response = await request.close();
    await response.drain<void>();
  }

  void close({bool force = false}) => _client.close(force: force);
}

Future<void> main() async {
  final api = ApiClient(Uri.parse('https://example.com/api/'));
  try {
    final user = await api.getJson('/users/1', query: {'expand': 'profile'});
    print(user['name']);
    await api.postJson('/events', {'type': 'login', 'at': DateTime.now().toIso8601String()});
  } on SocketException catch (e) {
    stderr.writeln('network error: ${e.message}');
  } finally {
    api.close();
  }
}
