import 'dart:async';
import 'dart:convert';

import 'package:family_ai_app/registry_client.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// A client whose server answers every request with [reply] and records it.
(HttpRegistryClient, List<http.Request>) clientReplying(
  Object reply, {
  int status = 200,
}) {
  final requests = <http.Request>[];
  final mock = MockClient((request) async {
    requests.add(request);
    return http.Response(jsonEncode(reply), status);
  });
  final client = HttpRegistryClient(
    Uri.parse('http://registry.test:8080'),
    httpClient: mock,
  );
  return (client, requests);
}

Map<String, Object?> bodyOf(http.Request request) =>
    jsonDecode(request.body) as Map<String, Object?>;

void main() {
  test('the endpoint is the base URL plus /graphql', () {
    expect(
      graphqlEndpoint(Uri.parse('http://127.0.0.1:8080')).toString(),
      'http://127.0.0.1:8080/graphql',
    );
    expect(
      graphqlEndpoint(Uri.parse('https://example.com/api/')).toString(),
      'https://example.com/api/graphql',
    );
  });

  test('createAccount posts the mutation and returns the id', () async {
    final (client, requests) = clientReplying({
      'data': {
        'createAccount': {'id': '7'},
      },
    });

    final id = await client.createAccount(
      email: 'ana@example.com',
      familyName: 'Silva',
    );

    expect(id, '7');
    expect(requests, hasLength(1));
    final request = requests.single;
    expect(request.method, 'POST');
    expect(request.url.toString(), 'http://registry.test:8080/graphql');
    expect(request.headers['content-type'], startsWith('application/json'));
    final body = bodyOf(request);
    expect(body['query'], createAccountMutation);
    expect(body['variables'], {
      'email': 'ana@example.com',
      'familyName': 'Silva',
    });
  });

  test('accountStatus selects only status and address', () async {
    final (client, requests) = clientReplying({
      'data': {
        'accountStatus': {
          'status': 'READY',
          'address': 'http://[fdaa::3]:8080',
        },
      },
    });

    final result = await client.accountStatus('7');

    expect(result!.status, AccountStatus.ready);
    expect(result.address, 'http://[fdaa::3]:8080');
    final body = bodyOf(requests.single);
    expect(body['variables'], {'id': '7'});
    final query = body['query'] as String;
    expect(query, accountStatusQuery);
    final selection = RegExp(r'accountStatus\(id: \$id\) \{([^}]*)\}')
        .firstMatch(query)!
        .group(1)!
        .trim()
        .split(RegExp(r'\s+'));
    expect(selection, ['status', 'address']);
  });

  test('accountStatus maps every status and an unknown id', () async {
    for (final (wire, status) in [
      ('PROVISIONING', AccountStatus.provisioning),
      ('FAILED', AccountStatus.failed),
    ]) {
      final (client, _) = clientReplying({
        'data': {
          'accountStatus': {'status': wire, 'address': null},
        },
      });
      final result = await client.accountStatus('1');
      expect(result!.status, status);
      expect(result.address, isNull);
    }

    final (client, _) = clientReplying({
      'data': {'accountStatus': null},
    });
    expect(await client.accountStatus('999'), isNull);
  });

  test('a GraphQL error throws its extensions code', () async {
    final (client, _) = clientReplying({
      'data': null,
      'errors': [
        {
          'message': 'An account with this email already exists.',
          'extensions': {'code': 'EMAIL_TAKEN'},
        },
      ],
    });

    expect(
      client.createAccount(email: 'ANA@example.com', familyName: 'Silva'),
      throwsA(
        isA<RegistryException>().having((e) => e.code, 'code', 'EMAIL_TAKEN'),
      ),
    );
  });

  test('a GraphQL error without a code is INTERNAL', () async {
    final (client, _) = clientReplying({
      'data': null,
      'errors': [
        {'message': 'boom'},
      ],
    });

    expect(
      client.accountStatus('1'),
      throwsA(
        isA<RegistryException>().having((e) => e.code, 'code', 'INTERNAL'),
      ),
    );
  });

  test('a connection failure is a network error', () async {
    final client = HttpRegistryClient(
      Uri.parse('http://registry.test'),
      httpClient: MockClient((_) async => throw http.ClientException('down')),
    );

    expect(
      client.createAccount(email: 'a@b.co', familyName: 'F'),
      throwsA(isA<RegistryNetworkException>()),
    );
  });

  test('a reply that is not GraphQL is a network error', () async {
    final mock = MockClient((_) async => http.Response('<html>', 502));
    final client = HttpRegistryClient(
      Uri.parse('http://registry.test'),
      httpClient: mock,
    );
    expect(client.accountStatus('1'), throwsA(isA<RegistryNetworkException>()));

    final (unexpected, _) = clientReplying({
      'data': {
        'accountStatus': {'status': 'SOMETHING_NEW'},
      },
    });
    expect(
      unexpected.accountStatus('1'),
      throwsA(isA<RegistryNetworkException>()),
    );
  });

  test('a request that takes too long is a network error', () async {
    final never = Completer<http.Response>();
    final client = HttpRegistryClient(
      Uri.parse('http://registry.test'),
      httpClient: MockClient((_) => never.future),
      requestTimeout: const Duration(milliseconds: 10),
    );

    expect(client.accountStatus('1'), throwsA(isA<RegistryNetworkException>()));
  });
}
