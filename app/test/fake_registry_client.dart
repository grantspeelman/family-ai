import 'dart:async';
import 'dart:collection';

import 'package:family_ai_app/registry_client.dart';

/// A [RegistryClient] for widget tests. Each call takes the next queued
/// answer; a test queues them before it acts and checks the recorded calls.
class FakeRegistryClient implements RegistryClient {
  final createCalls = <({String email, String familyName})>[];
  final statusCalls = <String>[];

  final _createAnswers = Queue<Future<String> Function()>();
  final _statusAnswers = Queue<Future<AccountProvisioning?> Function()>();

  /// The status returned once the queue of status answers is empty.
  AccountProvisioning? statusWhenEmpty = const AccountProvisioning(
    status: AccountStatus.provisioning,
  );

  void createReturns(String id) => _createAnswers.add(() async => id);

  void createThrows(Object error) =>
      _createAnswers.add(() async => throw error);

  /// Returns a completer the test finishes, to hold a request in flight.
  Completer<String> createWaits() {
    final completer = Completer<String>();
    _createAnswers.add(() => completer.future);
    return completer;
  }

  void statusReturns(AccountStatus status, {String? address}) => _statusAnswers
      .add(() async => AccountProvisioning(status: status, address: address));

  void statusThrows(Object error) =>
      _statusAnswers.add(() async => throw error);

  @override
  Future<String> createAccount({
    required String email,
    required String familyName,
  }) {
    createCalls.add((email: email, familyName: familyName));
    if (_createAnswers.isEmpty) {
      throw StateError('no createAccount answer queued');
    }
    return _createAnswers.removeFirst()();
  }

  @override
  Future<AccountProvisioning?> accountStatus(String id) {
    statusCalls.add(id);
    if (_statusAnswers.isEmpty) {
      return Future.value(statusWhenEmpty);
    }
    return _statusAnswers.removeFirst()();
  }
}
