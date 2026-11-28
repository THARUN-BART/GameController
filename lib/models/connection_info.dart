import 'package:flutter/material.dart';
import 'qr_payload.dart';

enum ConnectionStatus {
  disconnected,
  scanning,
  connecting,
  pairing,
  connected,
  reconnecting,
  failed,
}

@immutable
class ConnectionInfo {
  final ConnectionStatus status;
  final String? host;
  final int? port;
  final String? serverName;
  final String? pairingToken;
  final int latencyMs;
  final String? errorMessage;
  final QrPayload? lastPayload;
  final int reconnectAttempt;
  final int maxReconnectAttempts;
  final int? playerSlot;
  final String? gameMode;

  const ConnectionInfo({
    this.status = ConnectionStatus.disconnected,
    this.host,
    this.port,
    this.serverName,
    this.pairingToken,
    this.latencyMs = 0,
    this.errorMessage,
    this.lastPayload,
    this.reconnectAttempt = 0,
    this.maxReconnectAttempts = 5,
    this.playerSlot,
    this.gameMode,
  });

  bool get isConnected => status == ConnectionStatus.connected;
  bool get isConnecting =>
      status == ConnectionStatus.connecting || status == ConnectionStatus.pairing;
  bool get isReconnecting => status == ConnectionStatus.reconnecting;

  String get playerLabel => playerSlot != null ? 'P$playerSlot' : 'P1';

  Color get playerColor {
    switch (playerSlot) {
      case 1:
        return const Color(0xFF22C55E); // Green
      case 2:
        return const Color(0xFF38BDF8); // Cyan
      case 3:
        return const Color(0xFFF59E0B); // Amber
      case 4:
        return const Color(0xFFA855F7); // Purple
      default:
        return const Color(0xFF22C55E);
    }
  }

  String get displayStatus {
    switch (status) {
      case ConnectionStatus.disconnected:
        return 'Disconnected';
      case ConnectionStatus.scanning:
        return 'Scanning QR...';
      case ConnectionStatus.connecting:
        return 'Connecting to PC...';
      case ConnectionStatus.pairing:
        return 'Authenticating Token...';
      case ConnectionStatus.connected:
        return playerSlot != null ? 'Connected ($playerLabel)' : 'Connected';
      case ConnectionStatus.reconnecting:
        return 'Reconnecting ($reconnectAttempt/$maxReconnectAttempts)...';
      case ConnectionStatus.failed:
        return 'Connection Failed';
    }
  }

  ConnectionInfo copyWith({
    ConnectionStatus? status,
    String? host,
    int? port,
    String? serverName,
    String? pairingToken,
    int? latencyMs,
    String? errorMessage,
    QrPayload? lastPayload,
    int? reconnectAttempt,
    int? maxReconnectAttempts,
    int? playerSlot,
    String? gameMode,
  }) {
    return ConnectionInfo(
      status: status ?? this.status,
      host: host ?? this.host,
      port: port ?? this.port,
      serverName: serverName ?? this.serverName,
      pairingToken: pairingToken ?? this.pairingToken,
      latencyMs: latencyMs ?? this.latencyMs,
      errorMessage: errorMessage ?? this.errorMessage,
      lastPayload: lastPayload ?? this.lastPayload,
      reconnectAttempt: reconnectAttempt ?? this.reconnectAttempt,
      maxReconnectAttempts: maxReconnectAttempts ?? this.maxReconnectAttempts,
      playerSlot: playerSlot ?? this.playerSlot,
      gameMode: gameMode ?? this.gameMode,
    );
  }
}
