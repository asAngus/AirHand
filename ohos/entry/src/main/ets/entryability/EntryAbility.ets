import { AbilityConstant, UIAbility, Want } from '@kit.AbilityKit';
import { util } from '@kit.ArkTS';
import { window } from '@kit.ArkUI';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { AirhandController } from '../model/AirhandController';

export default class EntryAbility extends UIAbility {
  private applyWantImport(want: Want): void {
    const params = want.parameters;
    if (!params) {
      return;
    }
    const rawB64 = params['import_config_b64'] as string | undefined;
    if (!rawB64 || rawB64.length === 0) {
      return;
    }
    try {
      const b64 = new util.Base64Helper();
      const bytes = b64.decodeSync(rawB64);
      const decoder = util.TextDecoder.create('utf-8');
      const jsonStr = decoder.decodeToString(bytes);
      const counts = AirhandController.get().importConfig(jsonStr, true);
      hilog.info(0x0420, 'AirhandAbility', 'Imported config via want: servers=%{public}d devices=%{public}d',
        counts.servers, counts.devices);
    } catch (e) {
      hilog.error(0x0420, 'AirhandAbility', 'Failed to import config via want: %{public}s', JSON.stringify(e));
    }
  }

  onCreate(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    hilog.info(0x0420, 'AirhandAbility', 'EntryAbility onCreate');
    AirhandController.get().init(this.context);
    this.applyWantImport(want);
  }

  onNewWant(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    hilog.info(0x0420, 'AirhandAbility', 'EntryAbility onNewWant');
    AirhandController.get().init(this.context);
    this.applyWantImport(want);
  }

  onDestroy(): void {
    hilog.info(0x0420, 'AirhandAbility', 'EntryAbility onDestroy');
    AirhandController.get().shutdown();
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    windowStage.loadContent('pages/Index', (err) => {
      if (err.code) {
        hilog.error(0x0420, 'AirhandAbility', 'Failed to load Index: %{public}s', JSON.stringify(err));
        return;
      }
      windowStage.getMainWindow().then((win) => {
        win.setWindowSystemBarProperties({
          statusBarColor: '#0F1219',
          statusBarContentColor: '#E6EAF2',
          navigationBarColor: '#0F1219',
          navigationBarContentColor: '#E6EAF2',
        }).catch(() => {});
      }).catch(() => {});
    });
  }
}
