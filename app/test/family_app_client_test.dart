import 'dart:convert';

import 'package:family_ai_app/family_app_client.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

FamilyAppClient replying(String body, {int status = 200}) =>
    FamilyAppClient.forAddress(
      'http://family.test:8080',
      httpClient: MockClient((_) async => http.Response(body, status)),
    );

Matcher failsWith(String reason) => throwsA(
  isA<FamilyAppException>().having((e) => e.reason, 'reason', reason),
);

void main() {
  test('endpoints keep any path in the address', () {
    expect(
      familyAppEndpoint(Uri.parse('http://[fdaa::3]:8080'), 'notes').toString(),
      'http://[fdaa::3]:8080/notes',
    );
    expect(
      familyAppEndpoint(
        Uri.parse('https://f.example/app/'),
        'notes/2',
      ).toString(),
      'https://f.example/app/notes/2',
    );
  });

  test('only absolute http(s) addresses are accepted', () {
    final mock = MockClient((_) async => http.Response('', 200));
    for (final bad in ['', 'not a url', 'ftp://h/', '/notes', 'http://']) {
      expect(
        () => FamilyAppClient.forAddress(bad, httpClient: mock),
        failsWith('not an http(s) address'),
        reason: bad,
      );
    }
    expect(
      FamilyAppClient.forAddress('https://h:1', httpClient: mock).address,
      Uri.parse('https://h:1'),
    );
  });

  test('a note is parsed from the answer', () async {
    final client = replying(
      jsonEncode({'id': 4, 'body': 'hi', 'created_at': '2026-01-31 09:30:00'}),
    );
    final note = await client.readNote(4);
    expect(note.id, 4);
    expect(note.body, 'hi');
    expect(note.createdAt, '2026-01-31 09:30:00');
  });

  test('a non-2xx status fails', () async {
    expect(replying('', status: 404).readNote(1), failsWith('status 404'));
    expect(
      replying('internal server error', status: 500).createNote('x'),
      failsWith('status 500'),
    );
  });

  test('an answer that is not a note fails', () async {
    expect(replying('nope').readNote(1), failsWith('not JSON'));
    expect(replying('[]').readNote(1), failsWith('not a note'));
    expect(
      replying(jsonEncode({'id': '1', 'body': 'b', 'created_at': 'c'}))
          .readNote(1),
      failsWith('not a note'),
    );
  });

  test('a connection failure fails as unreachable', () async {
    final client = FamilyAppClient.forAddress(
      'http://family.test',
      httpClient: MockClient(
        (request) async => throw http.ClientException('refused', request.url),
      ),
    );
    expect(client.createNote('x'), failsWith('unreachable'));
  });
}
