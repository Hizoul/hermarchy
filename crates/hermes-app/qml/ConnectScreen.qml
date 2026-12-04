// Card T7 connect screen: landing/connect -> probe dashboard -> auth-mode
// detection (token-only vs basic-auth, mobile `AuthLoginScreen.kt` parity) ->
// save profile -> connected state. The Rust `App` bridge owns ALL state and
// logic (AGENTS.md: QML is dumb); this file only binds properties to widgets.
//
// Saved-profiles panel drives the three mobile StateViews (Loading/Error/
// Empty, loaded from the profile store); form errors are shown inline like
// mobile. Theme note: no color literals anywhere — the platform palette styles
// everything until card T10 lands the theme tokens (mobile issue #622 parity).
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // Probe-time mode gates (mobile DashboardAuthMode semantics).
    property bool probeTokenMode: app.probeDone && (app.authMode === "token" || app.authMode === "all")
    property bool probeBasicMode: app.probeDone && (app.authMode === "basic" || app.authMode === "all")
    property bool probeBrowserMode: app.probeDone && app.authMode === "browser"
    property bool providerComboVisible: root.probeBasicMode && app.providersDisplay.length > 1

    HScrollView {
        SmoothWheelHandler { flickable: formScroll.contentItem }
        id: formScroll
        anchors.fill: parent
        visible: !app.connected
        contentWidth: availableWidth

        ColumnLayout {
            x: 24
            width: formScroll.availableWidth - 48
            spacing: 12

            Item { Layout.fillWidth: true; Layout.preferredHeight: 16 }

            Label {
                text: qsTr("Connect to your Hermes dashboard")
                font.bold: true
                font.pixelSize: 22
            }
            Label {
                Layout.fillWidth: true
                text: qsTr("Probe a dashboard, sign in, and the connection is saved for future runs.")
                opacity: 0.85
                wrapMode: Text.Wrap
            }

            // ── Saved profiles: Loading / Error / Empty state views ──

            LoadingState {
                Layout.fillWidth: true
                visible: !app.profilesLoaded && app.storeError === ""
                subtitle: qsTr("Loading saved connections…")
            }

            ErrorState {
                Layout.fillWidth: true
                visible: app.profilesLoaded && app.storeError !== ""
                message: app.storeError
                onRetry: app.reload()
            }

            ColumnLayout {
                Layout.fillWidth: true
                spacing: 6
                visible: app.profilesLoaded && app.profileIds.length > 0

                Label {
                    text: qsTr("Use existing logged-in profile:")
                    font.bold: true
                }

                Repeater {
                    model: app.profileIds.length

                    delegate: RowLayout {
                        required property int index

                        Layout.fillWidth: true
                        spacing: 8

                        HButton {
                            Layout.fillWidth: true
                            text: qsTr("Enter as %1").arg(app.profileNames[index])
                            enabled: !app.busy
                            onClicked: app.connectSaved(app.profileIds[index])
                        }
                        Label {
                            text: app.profileDetails[index]
                            opacity: 0.7
                        }
                        // Default connection: the marker row clears it again,
                        // which turns launch auto-connect off.
                        HToolButton {
                            text: app.defaultConnection === app.profileIds[index]
                                ? qsTr("Default") : qsTr("Set as default")
                            enabled: !app.busy
                            onClicked: app.setDefaultConnection(
                                app.defaultConnection === app.profileIds[index]
                                    ? "" : app.profileIds[index])
                        }
                        HToolButton {
                            text: qsTr("Remove")
                            enabled: !app.busy
                            onClicked: app.removeProfile(app.profileIds[index])
                        }
                    }
                }
            }

            EmptyState {
                Layout.fillWidth: true
                visible: app.profilesLoaded && app.storeError === "" && app.profileIds.length === 0
                title: qsTr("No saved connections")
                subtitle: qsTr("Probe a dashboard below and connect — the connection is saved here for future runs.")
            }

            Rectangle { Layout.fillWidth: true; height: Theme.borderWidth; color: Theme.colorBorder; visible: app.profilesLoaded }

            // ── New connection form ──

            Label {
                text: qsTr("Server URL")
                font.bold: true
            }
            HTextField {
                id: urlField
                Layout.fillWidth: true
                enabled: !app.busy
                placeholderText: qsTr("http://127.0.0.1:9119")
                onTextChanged: if (app.probeDone) app.resetProbe()
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: 8

                HButton {
                    text: qsTr("Probe")
                    enabled: !app.busy && urlField.text.length > 0
                    visible: !app.probeDone || probeBrowserMode || app.authMode === ""
                    onClicked: app.probe(urlField.text)
                }
                HToolButton {
                    visible: app.probeDone && !app.busy
                    text: qsTr("Re-probe")
                    onClicked: app.probe(urlField.text)
                }
            }

            // Busy indicator for the probe/connect action (mobile inline
            // spinner under the form, auth_login_probing_dashboard copy).
            LoadingState {
                Layout.fillWidth: true
                visible: app.busy
                subtitle: app.busyLabel
            }

            Label {
                Layout.fillWidth: true
                visible: app.probeDone && !app.busy
                wrapMode: Text.Wrap
                text: app.gate === "gated"
                      ? qsTr("Dashboard gate is on — sign in with %1")
                            .arg(probeBrowserMode
                                 ? qsTr("the browser flow")
                                 : qsTr("username and password"))
                      : qsTr("Dashboard gate is off — token mode")
            }

            HTextField {
                id: tokenField
                Layout.fillWidth: true
                visible: probeTokenMode
                enabled: !app.busy
                echoMode: tokenRevealed ? TextInput.Normal : TextInput.Password
                placeholderText: qsTr("Session Token")
                property bool tokenRevealed: false

                RowLayout {
                    width: parent.width
                    HToolButton {
                        text: tokenField.tokenRevealed ? qsTr("Hide") : qsTr("Show")
                        onClicked: tokenField.tokenRevealed = !tokenField.tokenRevealed
                    }
                }
            }

            Label {
                Layout.fillWidth: true
                visible: probeTokenMode && app.probeDone && app.suggestedToken === "" && !app.busy
                opacity: 0.85
                wrapMode: Text.Wrap
                text: qsTr("No embedded session token found in the dashboard page — paste one (for example from ~/.hermes/dashboard-token.txt).")
            }

            // Saved gated profile: the username is prefilled and locked, so
            // only the password is typed (QoL t_c7c241a5).
            HTextField {
                id: usernameField
                Layout.fillWidth: true
                visible: probeBasicMode
                enabled: !app.busy && app.prefillUsername === ""
                placeholderText: qsTr("Username")
            }
            HTextField {
                id: passwordField
                Layout.fillWidth: true
                visible: probeBasicMode
                enabled: !app.busy
                echoMode: TextInput.Password
                placeholderText: qsTr("Password")
            }
            HComboBox {
                id: providerCombo
                Layout.fillWidth: true
                visible: providerComboVisible
                enabled: !app.busy
                model: app.providersDisplay
            }

            Label {
                Layout.fillWidth: true
                visible: probeBrowserMode
                wrapMode: Text.Wrap
                text: qsTr("Browser sign-in is not supported in the desktop app yet.")
            }

            HTextField {
                id: nameField
                Layout.fillWidth: true
                visible: app.probeDone
                enabled: !app.busy
                placeholderText: qsTr("Connection name (optional — defaults to host:port)")
            }

            // ── Form error surface (incl. the stale-token 401 copy) ──
            Label {
                Layout.fillWidth: true
                visible: app.formError !== "" && !app.busy
                wrapMode: Text.Wrap
                text: app.formError
            }

            RowLayout {
                Layout.fillWidth: true
                visible: !app.busy
                spacing: 8

                HButton {
                    text: qsTr("Connect")
                    visible: app.probeDone && !probeBrowserMode
                    enabled: app.probeDone && !app.busy
                    onClicked: app.connectNew(
                        nameField.text,
                        tokenField.text,
                        usernameField.text,
                        passwordField.text,
                        providerComboVisible
                            ? (app.providersNames[providerCombo.currentIndex] || "")
                            : "")
                }

                HButton {
                    text: qsTr("Refresh session token")
                    visible: app.formErrorAuth && app.failedConnection !== ""
                    enabled: !app.busy
                    onClicked: app.refreshSaved(app.failedConnection)
                }
            }

            Item { Layout.fillWidth: true; Layout.preferredHeight: 24 }
        }
    }

    // ── Connected state view ──
    EmptyState {
        id: connectedState
        anchors.centerIn: parent
        visible: app.connected
        title: qsTr("Connected to %1").arg(app.connectedName)
        subtitle: qsTr("%1 · authenticated with %2").arg(app.connectedUrl).arg(app.connectedAuth)
        showAction: true
        actionLabel: qsTr("Switch connection")
        onAction: app.backToForm()
    }

    // Why a password or token was not saved on the last connect.
    Label {
        anchors.top: connectedState.bottom
        anchors.horizontalCenter: connectedState.horizontalCenter
        anchors.topMargin: 12
        width: Math.min(parent.width - 48, 480)
        visible: app.connected && app.connectNotice !== ""
        wrapMode: Text.Wrap
        horizontalAlignment: Text.AlignHCenter
        text: app.connectNotice
    }

    // Auto-fill the SPA-embedded token when the probe suggests one (mobile
    // TOKEN_ONLY auto-populate parity).
    Connections {
        target: app
        function onProbeFinished(ok) {
            if (ok && (app.authMode === "token" || app.authMode === "all"))
                tokenField.text = app.suggestedToken
            if (ok && app.prefillUsername !== "")
                usernameField.text = app.prefillUsername
            if (ok && providerComboVisible)
                providerCombo.currentIndex = app.providersNames.indexOf(app.selectedProvider)
        }
    }
}