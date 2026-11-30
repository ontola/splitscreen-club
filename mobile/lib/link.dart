// What a scanned lobby QR (or a typed address) points at.
//
// The lobby prints three kinds of local links, all served by the opt-in web
// server on the GameNight PC (port 7913 by default):
//   http://192.168.1.20:7913/?r=ABC234                     room code
//   http://192.168.1.20:7913/studio?claim=<id>&link_revision=2   a character
//   http://192.168.1.20:7913/mobile                         just the host
// When the lobby is online, its QR points at the website instead:
//   https://splitscreen.club/studio#pair=<ticket>        a seat, needs sign-in
//   https://splitscreen.club/studio#room=ABC234          a hosted room code
import 'package:flutter/foundation.dart' show kIsWeb;

const int defaultWebPort = 7913;
const String hostedOrigin = 'https://splitscreen.club';

/// The website as people type it. It sends each device on to the browser
/// host or the app download itself.
const String siteAddress = 'splitscreen.club';

/// Origins of the hosted site. Links on the older addresses
/// (gamenight.ontola.io, gamepad.party) keep working during the move.
const Set<String> hostedOrigins = {
  hostedOrigin,
  'https://gamenight.ontola.io',
  'https://gamepad.party'
};

/// Where the app calls the website's API. The web build is served by the
/// site itself, under any of its names, and must call the name it was loaded
/// from: the API sends no CORS headers and the sign-in cookie belongs to that
/// name. Everywhere else (phones, a web build on the GameNight PC or in
/// development) it is [hostedOrigin].
final String apiOrigin = apiOriginFor(kIsWeb ? Uri.base : null);

String apiOriginFor(Uri? page) =>
    page != null && hostedOrigins.contains(page.origin)
        ? page.origin
        : hostedOrigin;

final RegExp _roomCode = RegExp(r'^[A-HJ-NP-Z2-9]{6}$');

bool isRoomCode(String code) => _roomCode.hasMatch(code);

/// The link that invites someone into a hosted room. It opens the app where
/// it is installed (an app link on /join), and the website everywhere else.
Uri roomInviteLink(String code) =>
    Uri.parse('$hostedOrigin/join?room=${code.toUpperCase()}');

class HostLink {
  /// Origin of the local GameNight web server, e.g. `http://192.168.1.20:7913`.
  final Uri base;
  final String? roomCode;
  final String? claim;
  final int? seat;
  final int linkRevision;

  /// A hosted lobby's one-time seat ticket.
  final String? pair;

  const HostLink(this.base,
      {this.roomCode, this.claim, this.seat, this.linkRevision = 0, this.pair});

  bool get hosted => hostedOrigins.contains(base.origin);

  /// Only the room/seat invitation survives sign-in, never arbitrary URLs.
  String? get appDestination {
    if (!hosted) return null;
    if (pair != null) {
      return Uri(path: '/app/', queryParameters: {'pair': pair!}).toString();
    }
    if (roomCode != null) {
      return Uri(path: '/app/', queryParameters: {'room': roomCode!})
          .toString();
    }
    return null;
  }
}

class LinkError implements Exception {
  final String message;
  const LinkError(this.message);
  @override
  String toString() => message;
}

/// Accepts a full lobby link, `host:port`, or a bare IP address.
HostLink parseHostLink(String input) {
  var text = input.trim();
  if (text.isEmpty) {
    throw const LinkError('Enter the address shown in the lobby.');
  }
  if (!text.contains('://')) text = 'http://$text';
  final Uri url;
  try {
    url = Uri.parse(text);
  } on FormatException {
    throw const LinkError('That is not a Splitscreen Club address.');
  }
  if (!['http', 'https'].contains(url.scheme) ||
      url.host.isEmpty ||
      url.userInfo.isNotEmpty) {
    throw const LinkError('That is not a Splitscreen Club address.');
  }
  final port = url.hasPort
      ? url.port
      : url.scheme == 'https'
          ? 443
          : (input.contains('://') ? 80 : defaultWebPort);
  final base = Uri(scheme: url.scheme, host: url.host, port: port);
  final path = url.path.isEmpty ? '/' : url.path;
  final known = path == '/' ||
      RegExp(r'^/(session(/[^/]+)?|studio|mobile|join|app)/?$').hasMatch(path);
  if (!known) {
    throw const LinkError(
        'This is not a Splitscreen Club sign-in QR. Try the code in the lobby.');
  }
  final q = url.queryParameters;
  final Map<String, String> fragment;
  try {
    fragment = Uri.splitQueryString(url.fragment);
  } on FormatException {
    throw const LinkError('That is not a Splitscreen Club address.');
  }
  final room = (q['room'] ?? q['r'] ?? fragment['room'])?.toUpperCase();
  final pair = q['pair'] ?? fragment['pair'];
  final seat = int.tryParse(q['seat'] ?? '');
  return HostLink(base,
      roomCode: room != null && isRoomCode(room) ? room : null,
      claim: q['claim'],
      seat: seat,
      linkRevision: int.tryParse(q['link_revision'] ?? '') ?? 0,
      pair:
          pair != null && pair.isNotEmpty && pair.length <= 200 ? pair : null);
}

/// The link in the sign-in email: `https://splitscreen.club/auth/app#code=123456`.
/// On Android it opens the app, which finishes the sign-in it started.
class SignInLink {
  final String code;
  const SignInLink(this.code);

  /// Null for any other URL.
  static SignInLink? parse(Uri uri) {
    if (uri.scheme != 'https') return null;
    if (!hostedOrigins.contains(uri.origin)) return null;
    if (uri.path != '/auth/app') return null;
    final Map<String, String> fragment;
    try {
      fragment = Uri.splitQueryString(uri.fragment);
    } on FormatException {
      return null;
    }
    final code = fragment['code'];
    if (code == null || !RegExp(r'^(\d{6}|\d{8})$').hasMatch(code)) return null;
    return SignInLink(code);
  }
}
