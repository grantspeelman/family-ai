import 'dart:async';
import 'dart:collection';
import 'dart:convert';

import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// A fake HTTP client standing in for a family's app in widget tests. Each
/// request takes the next queued answer; every request is recorded, so a
/// test can check exactly what the app sent and where.
class FakeFamilyApp {
  FakeFamilyApp() {
    client = MockClient((request) {
      requests.add(request);
      if (_answers.isEmpty) {
        throw StateError('no family app answer queued for $request');
      }
      return _answers.removeFirst()(request);
    });
  }

  late final http.Client client;
  final requests = <http.Request>[];
  final _answers = Queue<Future<http.Response> Function(http.Request)>();

  /// The `METHOD url` of each request, in order.
  List<String> get sent => [for (final r in requests) '${r.method} ${r.url}'];

  /// Answers with the note as the family app would, with [status].
  void note(int id, String body, String createdAt, {int status = 200}) =>
      _answers.add(
        (_) async => http.Response(
          jsonEncode({'id': id, 'body': body, 'created_at': createdAt}),
          status,
          headers: const {'content-type': 'application/json'},
        ),
      );

  /// Answers with an empty body and [status].
  void status(int status) =>
      _answers.add((_) async => http.Response('internal server error', status));

  /// Fails as a refused connection or a CORS refusal does in a browser.
  void unreachable() => _answers.add(
    (request) async =>
        throw http.ClientException('Connection refused', request.url),
  );

  /// Never answers, so the app's own timeout has to end the request.
  void hangs() => _answers.add((_) => Completer<http.Response>().future);
}
