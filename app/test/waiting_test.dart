import 'package:family_ai_app/main.dart';
import 'package:family_ai_app/registry_client.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'fake_family_app.dart';
import 'fake_registry_client.dart';

const interval = Duration(seconds: 1);
const timeout = Duration(seconds: 5);

const waiting = "Setting up your family's app…";
const ready = "Your family's app is ready.";
const failed = "Setting up your family's app failed.";
const slow = 'This is taking longer than expected.';

/// Pumps the app, submits a valid form and lands on the waiting state.
Future<FakeRegistryClient> submitAndWait(
  WidgetTester tester, {
  void Function(FakeRegistryClient client)? queue,
}) async {
  final client = FakeRegistryClient()..createReturns('7');
  queue?.call(client);
  // These tests stop at the ready state; test/handoff_test.dart covers what
  // the app then does with the family app.
  final familyApp = FakeFamilyApp()
    ..note(1, 'hello', '2026-01-31 09:30:00', status: 201)
    ..note(1, 'hello', '2026-01-31 09:30:00');
  await tester.pumpWidget(
    FamilyAiApp(
      client: client,
      familyAppHttp: familyApp.client,
      pollInterval: interval,
      pollTimeout: timeout,
    ),
  );
  await tester.enterText(find.byKey(const Key('email')), 'ana@example.com');
  await tester.enterText(find.byKey(const Key('familyName')), 'Silva');
  await tester.tap(find.byKey(const Key('submit')));
  await tester.pump();
  await tester.pump();
  return client;
}

void main() {
  testWidgets('polls until ready, then shows the ready state', (tester) async {
    final client = await submitAndWait(
      tester,
      queue: (client) => client
        ..statusReturns(AccountStatus.provisioning)
        ..statusReturns(AccountStatus.provisioning)
        ..statusReturns(AccountStatus.ready, address: 'http://[fdaa::3]:8080'),
    );

    expect(find.text(waiting), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(client.statusCalls, ['7']);

    await tester.pump(interval);
    expect(client.statusCalls, ['7', '7']);
    expect(find.text(waiting), findsOneWidget);

    await tester.pump(interval);
    expect(find.text(ready), findsOneWidget);
    expect(find.text('http://[fdaa::3]:8080'), findsOneWidget);
    expect(find.text(waiting), findsNothing);

    await tester.pump(interval * 10);
    expect(client.statusCalls, hasLength(3), reason: 'polling stops');
  });

  testWidgets('a failed status shows the failed state with a retry', (
    tester,
  ) async {
    final client = await submitAndWait(
      tester,
      queue: (client) => client
        ..statusReturns(AccountStatus.provisioning)
        ..statusReturns(AccountStatus.failed),
    );

    await tester.pump(interval);

    expect(find.text(failed), findsOneWidget);
    await tester.pump(interval * 10);
    expect(client.statusCalls, hasLength(2), reason: 'polling stops');

    await tester.tap(find.text('Try again'));
    await tester.pump();

    expect(find.text("Create your family's account"), findsOneWidget);
    expect(
      tester.widget<TextField>(find.byKey(const Key('email'))).controller!.text,
      'ana@example.com',
    );
  });

  testWidgets('an unknown account shows the failed state', (tester) async {
    final client = await submitAndWait(
      tester,
      queue: (client) => client.statusWhenEmpty = null,
    );

    expect(find.text(failed), findsOneWidget);
    expect(client.statusCalls, hasLength(1));
  });

  testWidgets('a timeout shows the failed state with retries', (tester) async {
    final client = await submitAndWait(tester);

    await tester.pump(timeout - interval);
    expect(find.text(waiting), findsOneWidget);

    await tester.pump(interval);
    expect(find.text(slow), findsOneWidget);
    final calls = client.statusCalls.length;
    await tester.pump(interval * 10);
    expect(client.statusCalls, hasLength(calls), reason: 'polling stops');

    // Keep waiting resumes polling the same account.
    client.statusReturns(AccountStatus.ready, address: 'http://10.0.0.1:8080');
    await tester.tap(find.text('Keep waiting'));
    await tester.pump();
    await tester.pump();

    expect(find.text(ready), findsOneWidget);
    expect(client.statusCalls.last, '7');
  });

  testWidgets('try again after a timeout returns to the form', (tester) async {
    await submitAndWait(tester);

    await tester.pump(timeout);
    await tester.tap(find.text('Try again'));
    await tester.pump();

    expect(find.text("Create your family's account"), findsOneWidget);
  });

  testWidgets('a poll that fails to connect keeps polling', (tester) async {
    final client = await submitAndWait(
      tester,
      queue: (client) => client
        ..statusThrows(const RegistryNetworkException())
        ..statusThrows(const RegistryException('INTERNAL'))
        ..statusReturns(AccountStatus.ready, address: 'http://10.0.0.1:8080'),
    );

    expect(find.text(waiting), findsOneWidget);
    await tester.pump(interval);
    expect(find.text(waiting), findsOneWidget);
    await tester.pump(interval);

    expect(find.text(ready), findsOneWidget);
    expect(client.statusCalls, hasLength(3));
  });
}
