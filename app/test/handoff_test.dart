import 'dart:convert';

import 'package:family_ai_app/main.dart';
import 'package:family_ai_app/registry_client.dart';
import 'package:family_ai_app/round_trip_view.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'fake_family_app.dart';
import 'fake_registry_client.dart';

const address = 'http://127.0.0.2:18080';
const createdAt = '2026-01-31 09:30:00';
const familyTimeout = Duration(seconds: 3);
const interval = Duration(seconds: 1);

const saving = "Saving a note to your family's app…";
const unreachable =
    "Could not reach your family's app. Check your connection and try again.";
const retry = Key('retryRoundTrip');

/// Pumps the app, submits the form and lets the registry report the account
/// ready at [readyAt], then lets the family app's first answers through.
Future<FakeRegistryClient> reachReady(
  WidgetTester tester,
  FakeFamilyApp familyApp, {
  String? readyAt = address,
}) async {
  final registry = FakeRegistryClient()
    ..createReturns('7')
    ..statusReturns(AccountStatus.provisioning)
    ..statusReturns(AccountStatus.ready, address: readyAt);
  await tester.pumpWidget(
    FamilyAiApp(
      client: registry,
      familyAppHttp: familyApp.client,
      familyAppTimeout: familyTimeout,
      pollInterval: interval,
      pollTimeout: const Duration(seconds: 30),
    ),
  );
  await tester.enterText(find.byKey(const Key('email')), 'ana@example.com');
  await tester.enterText(find.byKey(const Key('familyName')), 'Silva');
  await tester.tap(find.byKey(const Key('submit')));
  await tester.pump();
  await tester.pump();
  await tester.pump(interval);
  await tester.pump();
  await tester.pump();
  return registry;
}

String selectable(WidgetTester tester, String key) =>
    tester.widget<SelectableText>(find.byKey(Key(key))).data!;

void expectNoteShown(WidgetTester tester, {required String id}) {
  expect(selectable(tester, 'noteId'), id);
  expect(selectable(tester, 'noteBody'), roundTripNoteBody);
  expect(selectable(tester, 'noteCreatedAt'), createdAt);
  expect(find.text(unreachable), findsNothing);
  expect(find.byType(CircularProgressIndicator), findsNothing);
}

void main() {
  testWidgets('once ready, writes and reads a note straight from the family '
      'app and shows what was read', (tester) async {
    final familyApp = FakeFamilyApp()
      ..note(5, roundTripNoteBody, createdAt, status: 201)
      // What the read returns is what the screen shows.
      ..note(5, roundTripNoteBody, createdAt);
    final registry = await reachReady(tester, familyApp);

    expect(familyApp.sent, ['POST $address/notes', 'GET $address/notes/5']);
    final write = familyApp.requests.first;
    expect(write.headers['content-type'], startsWith('application/json'));
    expect(jsonDecode(write.body), {'body': roundTripNoteBody});

    expect(find.text("Your family's app is ready."), findsOneWidget);
    expectNoteShown(tester, id: '5');

    // No registry call for this step: polling stopped at ready.
    expect(registry.statusCalls, ['7', '7']);
    expect(registry.createCalls, hasLength(1));
    await tester.pump(interval * 10);
    expect(registry.statusCalls, hasLength(2));
    expect(familyApp.requests, hasLength(2));
  });

  testWidgets('shows a spinner while the family app answers', (tester) async {
    final familyApp = FakeFamilyApp()..hangs();
    await reachReady(tester, familyApp);

    expect(find.text(saving), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsOneWidget);

    await tester.pump(familyTimeout);
  });

  testWidgets('an unreachable family app shows an error and a retry that '
      'succeeds', (tester) async {
    final familyApp = FakeFamilyApp()..unreachable();
    await reachReady(tester, familyApp);

    expect(find.text(unreachable), findsOneWidget);
    expect(find.byKey(retry), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsNothing);

    familyApp
      ..note(9, roundTripNoteBody, createdAt, status: 201)
      ..note(9, roundTripNoteBody, createdAt);
    await tester.tap(find.byKey(retry));
    await tester.pump();
    await tester.pump();

    expectNoteShown(tester, id: '9');
    expect(familyApp.sent, [
      'POST $address/notes',
      'POST $address/notes',
      'GET $address/notes/9',
    ]);
  });

  testWidgets('a family app that does not answer in time shows the error, '
      'not an endless spinner', (tester) async {
    final familyApp = FakeFamilyApp()..hangs();
    await reachReady(tester, familyApp);
    expect(find.text(unreachable), findsNothing);

    await tester.pump(familyTimeout);
    await tester.pump();

    expect(find.text(unreachable), findsOneWidget);
    expect(find.byKey(retry), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsNothing);
  });

  testWidgets('a 5xx shows the error, and a retry after a failed read only '
      'reads again', (tester) async {
    final familyApp = FakeFamilyApp()
      ..note(3, roundTripNoteBody, createdAt, status: 201)
      ..status(500);
    await reachReady(tester, familyApp);

    expect(find.text(unreachable), findsOneWidget);

    familyApp.note(3, roundTripNoteBody, createdAt);
    await tester.tap(find.byKey(retry));
    await tester.pump();
    await tester.pump();

    expectNoteShown(tester, id: '3');
    expect(familyApp.sent, [
      'POST $address/notes',
      'GET $address/notes/3',
      'GET $address/notes/3',
    ]);
  });

  testWidgets('a 5xx on the write shows the error', (tester) async {
    final familyApp = FakeFamilyApp()..status(503);
    await reachReady(tester, familyApp);

    expect(find.text(unreachable), findsOneWidget);
    expect(familyApp.sent, ['POST $address/notes']);
  });

  testWidgets('a ready account with no address calls no family app', (
    tester,
  ) async {
    final familyApp = FakeFamilyApp();
    await reachReady(tester, familyApp, readyAt: null);

    expect(
      find.text("The registry did not say where your family's app is."),
      findsOneWidget,
    );
    expect(familyApp.requests, isEmpty);
  });

  testWidgets('an address that is not http(s) shows the error and sends '
      'nothing', (tester) async {
    final familyApp = FakeFamilyApp();
    await reachReady(tester, familyApp, readyAt: 'ftp://127.0.0.2');

    expect(find.text(unreachable), findsOneWidget);
    expect(familyApp.requests, isEmpty);
  });
}
