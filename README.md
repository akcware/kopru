# Köprü

Discord'u DPI engeline rağmen açan, menü çubuğunda (sistem tepsisinde) duran küçük bir uygulama.
Tek dosya; root yetkisi, sürücü, VPN ya da ayrı motor gerektirmez. DNS ayarına dokunmaz.

*A tiny menu bar / tray app that opens Discord on networks in Turkey that block it with DPI. The interface
is in Turkish.*

## İndir

| | |
|---|---|
| macOS 13+ (Intel ve Apple Silicon) | [kopru-macos-universal.zip](https://github.com/akcware/kopru/releases/latest/download/kopru-macos-universal.zip) |
| Windows 10/11 (x64) | [kopru-windows-x64.exe](https://github.com/akcware/kopru/releases/latest/download/kopru-windows-x64.exe) |
| Linux x64 | [kopru-linux-x64.tar.gz](https://github.com/akcware/kopru/releases/latest/download/kopru-linux-x64.tar.gz) |
| Linux arm64 | [kopru-linux-arm64.tar.gz](https://github.com/akcware/kopru/releases/latest/download/kopru-linux-arm64.tar.gz) |

Dosyalar imzalı değildir, bu yüzden ilk açılışta uyarı çıkar. İsterseniz kaynaktan kendiniz derleyin.

- **macOS:** Zip'i açıp uygulamayı Uygulamalar klasörüne taşıyın ve bir kez açmayı deneyin. Sonra
  Sistem Ayarları → Gizlilik ve Güvenlik → **Yine de Aç**.
- **Windows:** SmartScreen uyarısında **Ek bilgi** → **Yine de çalıştır**.
- **Linux:** `tar -xzf kopru-linux-x64.tar.gz && ./kopru`

Şimdilik yalnızca macOS'ta gerçek Discord ile denendi; ayrıntılar [Durum](#durum) bölümünde. Windows ya da
Linux'ta denerseniz sonucu [issue](https://github.com/akcware/kopru/issues) olarak yazmanız çok yardımcı olur.

## Ne yapar?

- `127.0.0.1` üzerinde bir HTTP proxy açar ve Discord'u bu proxy ile başlatır. Güncelleyici
  `--proxy-server` parametresini yok saydığı için proxy ona `HTTPS_PROXY` ile de verilir.
- Discord'un yeni Rust istemcisi (Phoenix) sistemin proxy kuralına baktığı için, açıkken macOS ve
  Windows'a yalnızca Discord adreslerini Köprü'ye yönlendiren bir kural (PAC) ekler ve çıkarken kapatır.
  Başkasının koyduğu kurala dokunmaz. Tarayıcıdaki Discord da bu sayede açılır.
- Discord'a giden bağlantılarda TLS ClientHello'yu sunucu adının ortasından böler; DPI adı okuyamaz.
  Dört yöntemi gerçek bağlantıda dener ve ilk çalışanı kullanır. Şifreleme uçtan uca kalır.
- Discord adreslerini DNS over HTTPS ile (1.1.1.1, 8.8.8.8) çözer; sağlayıcının engelli DNS'i etkilemez.
- Discord güncellemeden sonra ya da Dock'tan proxy'siz açılırsa kapatıp proxy ile yeniden açar
  (3 dakikada en fazla 3 kez).
- Discord dışındaki adresleri değiştirmeden geçirir.

## Kullanım

Uygulamayı açın, simgeden **Discord'u aç**'ı seçin. Köprü'den çıkınca Discord'un bağlantısı da kesilir.

```
kopru --check     yöntemleri dener, sonuçları yazar (Windows'ta çıktı görünmez)
kopru --no-tray   simgesiz çalışır ve Discord'u açar
kopru --reset     sisteme eklenen kuralı kapatır
```

Köprü çökerse ya da zorla kapatılırsa kural geride kalır ama etkisizdir: dosyası okunamayınca sistem
doğrudan bağlanır. Bir sonraki açılışta ya da `--reset` ile temizlenir. macOS'ta yönetici olmayan
hesaplar kuralı ekleyemez; Electron istemcisi yine çalışır.

GNOME'da simge için *AppIndicator* eklentisi gerekir; yoksa `--no-tray` kullanın.

## Derleme

```
cargo build --release          # Windows, Linux, macOS
./scripts/bundle-macos.sh      # dist/Köprü.app ("universal": Intel + Apple Silicon)
```

## Durum

| | macOS | Linux | Windows |
|---|---|---|---|
| Derleme ve birim testleri | ✅ | ✅ | ✅ |
| Bölünmüş bağlantıyı Discord kabul ediyor | ✅ | ✅ | ✅ |
| Engelli bağlantıda proxy | ✅ | ✅ (konteyner) | denenmedi |
| Discord (Electron) açma ve düzeltme | ✅ 0.0.429 | yalnızca taklit programla | denenmedi |
| Discord Phoenix (Rust) | ✅ 2.0.102170 | kural desteği yok | kural ekleniyor, istemciyle denenmedi |
| Tepsi menüsü | elle denenmedi | denenmedi | uygulama açılıyor, menü denenmedi |

Sesli sohbet (UDP) proxy'den geçmez, doğrudan gider; engelli bir bağlantıda henüz denenmedi.

## Lisans

Discord Inc. ile bağlantılı değildir. MIT. Yöntemler [byedpi](https://github.com/hufrea/byedpi) ve
[zapret](https://github.com/bol-van/zapret) projelerinden bilinir; kod onlardan alınmadı.
