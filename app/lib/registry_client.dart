import 'dart:async';
import 'dart:convert';

import 'package:http/http.dart' as http;

/// The registry's base URL, set at build time with
/// `--dart-define=REGISTRY_URL=...`. Defaults to a registry run locally.
const String registryUrl = String.fromEnvironment(
  'REGISTRY_URL',
  defaultValue: 'http://127.0.0.1:8080',
);

/// The `createAccount` mutation. It asks only for the id, the one field the
/// app needs, so the email and family name are not sent back.
const String createAccountMutation =
    r'mutation CreateAccount($email: String!, $familyName: String!) '
    r'{ createAccount(email: $email, familyName: $familyName) { id } }';

/// The `accountStatus` query. It selects only the status and the address.
const String accountStatusQuery =
    r'query AccountStatus($id: ID!) { accountStatus(id: $id) { status address } }';

/// Where an account's family app is in being set up.
enum AccountStatus { provisioning, ready, failed }

/// An account's provisioning status and, once ready, its family app address.
class AccountProvisioning {
  const AccountProvisioning({required this.status, this.address});

  final AccountStatus status;
  final String? address;
}

/// The registry answered with a GraphQL error. [code] is its
/// `extensions.code`, such as `EMAIL_TAKEN`, or `INTERNAL` when it has none.
class RegistryException implements Exception {
  const RegistryException(this.code);

  final String code;

  @override
  String toString() => 'RegistryException($code)';
}

/// The registry could not be reached, or did not answer with GraphQL.
class RegistryNetworkException implements Exception {
  const RegistryNetworkException();

  @override
  String toString() => 'RegistryNetworkException';
}

/// What the app needs from the registry.
abstract class RegistryClient {
  /// Creates an account and returns its id.
  Future<String> createAccount({
    required String email,
    required String familyName,
  });

  /// The account's provisioning status, or null for an unknown id.
  Future<AccountProvisioning?> accountStatus(String id);
}

/// `<baseUrl>/graphql`, keeping any path in [baseUrl].
Uri graphqlEndpoint(Uri baseUrl) {
  final path = baseUrl.path.endsWith('/')
      ? baseUrl.path.substring(0, baseUrl.path.length - 1)
      : baseUrl.path;
  return baseUrl.replace(path: '$path/graphql');
}

/// A [RegistryClient] that talks GraphQL over HTTP to `<baseUrl>/graphql`.
class HttpRegistryClient implements RegistryClient {
  HttpRegistryClient(
    Uri baseUrl, {
    http.Client? httpClient,
    this.requestTimeout = const Duration(seconds: 15),
  }) : _endpoint = graphqlEndpoint(baseUrl),
       _http = httpClient ?? http.Client();

  final Uri _endpoint;
  final http.Client _http;
  final Duration requestTimeout;

  @override
  Future<String> createAccount({
    required String email,
    required String familyName,
  }) async {
    final data = await _send(createAccountMutation, {
      'email': email,
      'familyName': familyName,
    });
    final account = data['createAccount'];
    if (account is Map && account['id'] is String) {
      return account['id'] as String;
    }
    throw const RegistryNetworkException();
  }

  @override
  Future<AccountProvisioning?> accountStatus(String id) async {
    final data = await _send(accountStatusQuery, {'id': id});
    final account = data['accountStatus'];
    if (account == null) {
      return null;
    }
    if (account is! Map) {
      throw const RegistryNetworkException();
    }
    final status = switch (account['status']) {
      'PROVISIONING' => AccountStatus.provisioning,
      'READY' => AccountStatus.ready,
      'FAILED' => AccountStatus.failed,
      _ => throw const RegistryNetworkException(),
    };
    final address = account['address'];
    return AccountProvisioning(
      status: status,
      address: address is String ? address : null,
    );
  }

  /// Posts one GraphQL request and returns its `data`. Throws
  /// [RegistryException] for a GraphQL error and [RegistryNetworkException]
  /// for anything else that goes wrong.
  Future<Map<String, Object?>> _send(
    String query,
    Map<String, Object?> variables,
  ) async {
    final Object? body;
    try {
      final response = await _http
          .post(
            _endpoint,
            headers: const {'content-type': 'application/json'},
            body: jsonEncode({'query': query, 'variables': variables}),
          )
          .timeout(requestTimeout);
      body = jsonDecode(utf8.decode(response.bodyBytes));
    } on Exception {
      // Covers http.ClientException, TimeoutException and FormatException.
      throw const RegistryNetworkException();
    }
    if (body is! Map) {
      throw const RegistryNetworkException();
    }
    final errors = body['errors'];
    if (errors is List && errors.isNotEmpty) {
      final first = errors.first;
      final extensions = first is Map ? first['extensions'] : null;
      final code = extensions is Map ? extensions['code'] : null;
      throw RegistryException(code is String ? code : 'INTERNAL');
    }
    final data = body['data'];
    if (data is! Map<String, Object?>) {
      throw const RegistryNetworkException();
    }
    return data;
  }
}
