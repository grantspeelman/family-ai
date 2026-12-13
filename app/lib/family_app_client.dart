import 'dart:async';
import 'dart:convert';

import 'package:http/http.dart' as http;

/// A note as the family app stores it.
class Note {
  const Note({required this.id, required this.body, required this.createdAt});

  final int id;
  final String body;

  /// When the family app stored the note, as it sent it: UTC, in the form
  /// `YYYY-MM-DD HH:MM:SS`.
  final String createdAt;

  @override
  String toString() => 'Note($id)';
}

/// The family app could not be reached, did not answer in time, answered
/// with a status other than 2xx, or did not answer with a note.
class FamilyAppException implements Exception {
  const FamilyAppException(this.reason);

  /// What went wrong, for logs and tests. Not shown to people.
  final String reason;

  @override
  String toString() => 'FamilyAppException($reason)';
}

/// `<address>/<path>`, keeping any path already in [address].
Uri familyAppEndpoint(Uri address, String path) {
  final base = address.path.endsWith('/')
      ? address.path.substring(0, address.path.length - 1)
      : address.path;
  return address.replace(path: '$base/$path');
}

/// Talks straight to one family's app at the address the registry returned,
/// never through the registry.
class FamilyAppClient {
  FamilyAppClient(
    this.address, {
    required http.Client httpClient,
    this.requestTimeout = const Duration(seconds: 15),
  }) : _http = httpClient;

  /// Parses [address] as the registry returned it. Throws
  /// [FamilyAppException] unless it is an absolute `http` or `https` URL.
  factory FamilyAppClient.forAddress(
    String address, {
    required http.Client httpClient,
    Duration requestTimeout = const Duration(seconds: 15),
  }) {
    final uri = Uri.tryParse(address);
    if (uri == null ||
        !(uri.isScheme('http') || uri.isScheme('https')) ||
        uri.host.isEmpty) {
      throw const FamilyAppException('not an http(s) address');
    }
    return FamilyAppClient(
      uri,
      httpClient: httpClient,
      requestTimeout: requestTimeout,
    );
  }

  final Uri address;
  final http.Client _http;
  final Duration requestTimeout;

  /// `POST /notes`: stores a note with [body] and returns it as stored.
  Future<Note> createNote(String body) => _note(
    () => _http.post(
      familyAppEndpoint(address, 'notes'),
      headers: const {'content-type': 'application/json'},
      body: jsonEncode({'body': body}),
    ),
  );

  /// `GET /notes/{id}`: reads the note with [id] back from the database.
  Future<Note> readNote(int id) =>
      _note(() => _http.get(familyAppEndpoint(address, 'notes/$id')));

  /// Sends one request and parses the note it answers with.
  Future<Note> _note(Future<http.Response> Function() send) async {
    final http.Response response;
    try {
      response = await send().timeout(requestTimeout);
    } on TimeoutException {
      throw const FamilyAppException('timed out');
    } on Exception {
      // Covers http.ClientException: refused, unreachable, or CORS refusal.
      throw const FamilyAppException('unreachable');
    }
    if (response.statusCode < 200 || response.statusCode > 299) {
      throw FamilyAppException('status ${response.statusCode}');
    }
    final Object? json;
    try {
      json = jsonDecode(utf8.decode(response.bodyBytes));
    } on FormatException {
      throw const FamilyAppException('not JSON');
    }
    if (json is Map &&
        json['id'] is int &&
        json['body'] is String &&
        json['created_at'] is String) {
      return Note(
        id: json['id'] as int,
        body: json['body'] as String,
        createdAt: json['created_at'] as String,
      );
    }
    throw const FamilyAppException('not a note');
  }
}
