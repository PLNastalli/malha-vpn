# Android e iOS

Os dois aplicativos usam o motor do desktop (`crates/core`) por meio de `crates/mobile`. A
interface é nativa e conversa com ele por mensagens JSON. Nada do protocolo é reescrito.

| | Android | iOS |
|---|---|---|
| Interface | `mobile/android`, Kotlin sem bibliotecas | `mobile/ios`, SwiftUI |
| VPN | `VpnService`, num serviço em primeiro plano | Packet Tunnel, num processo separado |
| Chaves | arquivo cifrado pelo Android Keystore | Keychain, sem sair do aparelho |
| Mínimo | Android 8 | iOS 16 |

Só as redes virtuais passam pela VPN; o resto da internet segue normal. Não precisa de root nem
de jailbreak. Ao trocar de Wi-Fi para dados, a conexão é refeita sem esperar a antiga cair.

## O que cada sistema não permite

- **iOS:** hospedar servidor em segundo plano, escolher quais aplicativos usam a VPN e, sem uma
  autorização especial da Apple, receber buscas de partida em rede local.
- **Android:** hospedar funciona enquanto a Malha está aberta ou a VPN ligada. Em dados móveis
  quase sempre há CGNAT: configure um relay de apoio no servidor.
- **Os dois:** a função `janela` dos scripts Rhai não muda a tela; `aparencia` funciona.
- Links `https://` de convite abrem a página web, e o botão dela abre o aplicativo.

## Compilar para Android

Precisa do Android SDK, do NDK, do JDK 17, do Gradle 8.10 e do `cargo-ndk` 3.

    rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
    mobile/android/nucleo.sh
    cd mobile/android && gradle assembleRelease bundleRelease

**Assinatura.** O Android só atualiza um aplicativo se a chave for a mesma. Crie a sua e guarde-a bem:

    keytool -genkeypair -keystore malha.jks -alias malha -keyalg RSA -keysize 4096 -validity 10000

Localmente, informe `MALHA_KEYSTORE` (caminho), `MALHA_KEYSTORE_PASSWORD`, `MALHA_KEY_ALIAS` e
`MALHA_KEY_PASSWORD`. No GitHub, crie os segredos `MALHA_KEYSTORE_BASE64` (o arquivo em base64) e os
três outros. Sem eles, o CI assina com uma chave de teste que muda a cada compilação: para
atualizar, é preciso desinstalar, o que apaga a identidade do aparelho.

Para a Play Store, envie o `.aab`. A loja exige uma declaração de uso de `VpnService`.

## Compilar para iOS

Precisa de um Mac com Xcode, de `brew install xcodegen` e, para rodar num aparelho, de uma conta
paga de desenvolvedor da Apple: a extensão de VPN não funciona com conta gratuita.

    DEVELOPMENT_TEAM=XXXXXXXXXX mobile/ios/nucleo.sh
    open mobile/ios/MalhaVPN.xcodeproj

No portal da Apple, ative **Network Extensions** e **Keychain Sharing** para `com.malha.vpn` e
`com.malha.vpn.tunel`, ou troque os identificadores em `project.yml`. Se trocar, mude também
`providerBundleIdentifier` em `Malha/Client.swift`. Para distribuir: **Product > Archive**.

O `.ipa` das releases vai sem assinatura e não instala direto; serve para quem vai assinar.
A VPN não funciona no simulador, por limite da Apple.
