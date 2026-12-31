// Linked into the macOS test executable only. Exercise this process's own
// NSView. Never use global input, system accessibility permissions or settings.
#import <Cocoa/Cocoa.h>
#import <objc/runtime.h>

static void require(BOOL ok, const char *message) {
    if (!ok) {
        fprintf(stderr, "AppKit check failed: %s\n", message);
        exit(1);
    }
}

static id findControl(id node, NSString *role, NSString *prefix) {
    if ([[node accessibilityRole] isEqual:role] &&
        (!prefix || [[node accessibilityTitle] hasPrefix:prefix])) return node;
    for (id child in [node accessibilityChildren]) {
        id result = findControl(child, role, prefix);
        if (result) return result;
    }
    return nil;
}

static int phase;
static NSString *scenario;
static NSString *pickerTarget;

// Only the separately linked test application has this override. The folder
// must be set before runModal. Changing directoryURL on a running panel does
// not necessarily change its selected URLs. Leave the real rfd call intact.
static void setInitialFolder(void) {
    SEL selector = @selector(runModal);
    Class cls = NSOpenPanel.class;
    Method method = class_getInstanceMethod(cls, selector);
    NSModalResponse (*run)(id, SEL) = (void *)method_getImplementation(method);
    IMP start = imp_implementationWithBlock(^NSModalResponse(NSOpenPanel *panel) {
        panel.directoryURL = [NSURL fileURLWithPath:pickerTarget isDirectory:YES];
        return run(panel, selector);
    });
    // runModal is normally inherited from NSSavePanel. Override only NSOpenPanel.
    class_replaceMethod(cls, selector, start, method_getTypeEncoding(method));
}

static void selectTestFolder(void) {
    NSOpenPanel *panel = (NSOpenPanel *)NSApp.modalWindow;
    require([panel isKindOfClass:NSOpenPanel.class] && panel.canChooseDirectories &&
            !panel.canChooseFiles && !panel.allowsMultipleSelection, "expected a single folder picker");
    NSArray<NSURL *> *urls = panel.URLs;
    // The system may return the previous selection for a few frames.
    if (urls.count != 1 || ![urls.firstObject.path isEqual:pickerTarget]) return;
    require(urls.firstObject.isFileURL && [panel.directoryURL.path isEqual:pickerTarget],
            "picker selection is outside fixture");
    // Supply the modal response locally. Do not send a system-wide keystroke
    // or try to drive the separate OS process that hosts the Open button.
    [NSApp stopModalWithCode:NSModalResponseOK];
}

static void finish(void) {
    printf("APPKIT PASS %s\n", scenario.UTF8String);
    fflush(stdout);
    phase = -1;
    [NSApp terminate:nil];
}

static BOOL hasText(id node, NSString *fragment) {
    if ([[node accessibilityRole] isEqual:@"AXStaticText"] &&
        [[node accessibilityValue] containsString:fragment]) return YES;
    for (id child in [node accessibilityChildren]) {
        if (hasText(child, fragment)) return YES;
    }
    return NO;
}

// The test launcher supplies only its own disposable targets. Credentials
// travel over stdin and must never appear in diagnostics or AX values.
static void checkout(NSView *view) {
    NSDictionary *env = NSProcessInfo.processInfo.environment;
    NSString *url = env[@"LAB_URL"];
    NSString *destination = env[@"LAB_DEST"];
    BOOL local = [scenario hasPrefix:@"file"];
    BOOL en = [env[@"LAB_ENGLISH"] isEqual:@"1"];
    NSString *address = en ? @"Repository URL" : @"仓库地址";
    NSString *folder = en ? @"Destination" : @"目标目录";
    id submit = findControl(view, @"AXButton", en ? @"Check out" : @"检出");
    id username = findControl(view, @"AXTextField", en ? @"Username" : @"账号");
    id password = findControl(view, @"AXTextField", en ? @"Password" : @"密码");
    id save = findControl(view, @"AXCheckBox", en ? @"Save in system" : @"保存到系统");
    static NSString *secret;
    switch (phase) {
        case 0: {
            id open = findControl(view, @"AXButton", en ? @"Check out from repository" : @"从仓库检出");
            if (!open) return;
            require([open accessibilityPerformPress], "open checkout");
            break;
        }
        case 1: {
            id field = findControl(view, @"AXTextField", address);
            if (!field || !submit) return;
            require(![submit isAccessibilityEnabled] &&
                    [[submit accessibilityHelp] containsString:en ? @"repository URL" : @"仓库地址"], "missing URL");
            if ([scenario isEqual:@"file-picker"]) {
                pickerTarget = env[@"LAB_SOURCE"];
                require([findControl(view, @"AXButton", @"本地仓库…") accessibilityPerformPress],
                        "choose local repository");
            } else {
                [field setAccessibilityValue:url];
            }
            break;
        }
        case 2: {
            if (![[findControl(view, @"AXTextField", address) accessibilityValue] isEqual:url]) return;
            if (local) {
                require(!password && !username && !save, "local credential controls");
                require(hasText(view, en ? @"repository hooks" : @"仓库钩子"), "local hook warning");
            }
            id field = findControl(view, @"AXTextField", folder);
            require(field && ![submit isAccessibilityEnabled] &&
                    [[submit accessibilityHelp] containsString:en ? @"checkout directory" : @"检出目录"], "missing destination");
            if ([scenario isEqual:@"file-picker"]) {
                pickerTarget = destination;
                require([findControl(view, @"AXButton", @"选择…") accessibilityPerformPress],
                        "choose checkout folder");
            } else {
                [field setAccessibilityValue:destination];
            }
            break;
        }
        case 3:
            if (![[findControl(view, @"AXTextField", folder) accessibilityValue] isEqual:destination]) return;
            if (local) {
                phase = 5;
                return;
            }
            require(username && password && save && [[save accessibilityValue] isEqual:@0], "credentials default");
            require([[password accessibilitySubrole] isEqual:@"AXSecureTextField"], "secure input");
            [username setAccessibilityValue:@"fixture"];
            break;
        case 4: {
            if (![[username accessibilityValue] isEqual:@"fixture"]) return;
            NSData *data = [NSFileHandle.fileHandleWithStandardInput readDataToEndOfFile];
            secret = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
            require(secret.length > 20, "missing test input");
            [password setAccessibilityValue:secret];
            break;
        }
        case 5:
            if (!local) {
                NSString *value = [password accessibilityValue];
                require(![value containsString:secret] && [[save accessibilityValue] isEqual:@0], "secret exposed or saved");
            }
            if (!submit || ![submit isAccessibilityEnabled]) return;
            [submit setAccessibilityFocused:YES];
            break;
        case 6: {
            NSRect bounds = [view.window convertRectToScreen:[view convertRect:view.bounds toView:nil]];
            NSRect button = [submit accessibilityFrame];
            if (!NSContainsRect(bounds, button) || NSIsEmptyRect(button)) return;
            require([submit accessibilityPerformPress], "confirm checkout");
            break;
        }
        case 7: {
            if ([scenario isEqual:@"file-existing"] || [scenario isEqual:@"expired"]) {
                NSString *error = local ? @"Checkout destination must be empty" :
                    (en ? @"Certificate verification failed" : @"无法验证服务器证书");
                if (!hasText(view, error)) return;
                require(findControl(view, @"AXButton", en ? @"Inspect destination" : @"尝试打开目标目录") != nil,
                        "missing recovery action");
                require(!password || ![[password accessibilityValue] length], "password retained on failure");
                require([findControl(view, @"AXButton", en ? @"Cancel" : @"取消") accessibilityPerformPress], "cancel checkout");
                break;
            }
            if (!hasText(view, en ? @"Working copy r1" : (local ? @"工作副本 r7" : @"工作副本 r1"))) return;
            require(!findControl(view, @"AXTextField", address), "checkout dialog not closed");
            finish();
            return;
        }
        case 8:
            if (!findControl(view, @"AXButton", en ? @"Open working copy" : @"打开工作副本")) return;
            finish();
            return;
    }
    phase++;
}

static void updateCopy(NSView *view) {
    id update = findControl(view, @"AXButton", @"更新");
    if (phase == 0) {
        if (!hasText(view, @"工作副本 r7") || ![update isAccessibilityEnabled]) return;
        require([update accessibilityPerformPress], "open update");
    } else if (phase == 1) {
        if (!hasText(view, @"更新到 HEAD")) return;
        require([update accessibilityPerformPress], "confirm update");
    } else {
        if (hasText(view, @"工作副本 r8")) finish();
        return;
    }
    phase++;
}

static void openPanel(NSView *view) {
    NSWindow *modal = NSApp.modalWindow;
    if (modal) {
        require([modal isKindOfClass:NSOpenPanel.class], "unexpected modal window");
        NSOpenPanel *panel = (NSOpenPanel *)modal;
        require(panel.canChooseDirectories && !panel.canChooseFiles && !panel.allowsMultipleSelection,
                "folder picker configuration");
        if (phase == 1) {
            phase = 2;
            [panel cancel:nil];
        }
        return;
    }
    if (phase == 1 && pickerTarget) {
        if (!hasText(view, @"工作副本 r7") || !hasText(view, @"speed = 2")) return;
        finish();
        return;
    }
    id open = findControl(view, @"AXButton", @"打开工作副本…");
    if (!open) return;
    if (phase == 0) {
        phase++;
        pickerTarget = NSProcessInfo.processInfo.environment[@"LAB_SOURCE"];
        require([open accessibilityPerformPress], "open folder picker");
    } else if (phase == 2) {
        require([open isAccessibilityEnabled] && !findControl(view, @"AXButton", @"提交  "), "cancelled picker");
        finish();
    }
}

static void key(NSView *view, unsigned short code, NSString *text, NSEventModifierFlags flags) {
    for (int up = 0; up < 2; up++) {
        NSEvent *event = [NSEvent keyEventWithType:up ? NSEventTypeKeyUp : NSEventTypeKeyDown
            location:NSZeroPoint modifierFlags:flags timestamp:NSProcessInfo.processInfo.systemUptime
            windowNumber:view.window.windowNumber context:nil characters:text
            charactersIgnoringModifiers:text isARepeat:NO keyCode:code];
        if (up) [view keyUp:event];
        else [view keyDown:event];
    }
}

// Observe AX focus, but move it and activate controls only with native keys.
static void keyboard(NSView *view) {
    id check = findControl(view, @"AXCheckBox", @"notes.txt");
    id note = findControl(view, @"AXTextArea", nil);
    id review = findControl(view, @"AXButton", @"复核路径");
    id commit = findControl(view, @"AXButton", @"确认提交");
    id submit = findControl(view, @"AXButton", @"提交  ");
    switch (phase) {
        case 0:
            if (!check || ![submit isAccessibilityEnabled] || !hasText(view, @"keyboard edit")) return;
            require([[check accessibilityValue] isEqual:@0], "initial keyboard selection");
            // Simulate focus within the isolated process. Do not activate or
            // redirect system keyboard focus away from another application.
            [NSNotificationCenter.defaultCenter postNotificationName:NSWindowDidBecomeKeyNotification object:view.window];
            key(view, 49, @" ", 0);
            break;
        case 1:
            if (![[submit accessibilityTitle] isEqual:@"提交  1"]) return;
            require([[check accessibilityValue] isEqual:@1], "keyboard selection scope");
            key(view, 36, @"\r", NSEventModifierFlagCommand);
            break;
        case 2:
            if (!note || !review) return;
            require(![review isAccessibilityEnabled], "empty keyboard message accepted");
            if (![note isAccessibilityFocused]) return key(view, 48, @"\t", 0);
            key(view, 40, @"k", 0);
            break;
        case 3:
            if (![[note accessibilityValue] isEqual:@"k"] || ![review isAccessibilityEnabled]) return;
            if (![review isAccessibilityFocused]) return key(view, 48, @"\t", 0);
            key(view, 36, @"\r", 0);
            break;
        case 4:
            if (!commit || !hasText(view, @"复核提交")) return;
            require(hasText(view, @"notes.txt") && hasText(view, @"1 条路径受影响") &&
                    hasText(view, @"1 项其他改动"), "keyboard review scope");
            if (![commit isAccessibilityFocused]) return key(view, 48, @"\t", 0);
            key(view, 36, @"\r", 0);
            break;
        case 5:
            if (!hasText(view, @"混合版本 r8–r9") || ![submit isAccessibilityEnabled]) return;
            require(!check && [[submit accessibilityTitle] isEqual:@"提交  0"], "keyboard commit status");
            finish();
            return;
    }
    phase++;
}

static void conflict(NSView *view) {
    id update = findControl(view, @"AXButton", @"更新");
    id result = findControl(view, @"AXTextArea", @"合并结果");
    id review = findControl(view, @"AXButton", @"复核并标记");
    id checked = findControl(view, @"AXCheckBox", @"我已检查完整结果");
    id save = findControl(view, @"AXButton", @"保存并标记已解决");
    NSString *merged = @"class Logic { int limit = 10; }\n";
    switch (phase) {
        case 0:
            if (!hasText(view, @"混合版本 r7–r8") || ![update isAccessibilityEnabled]) return;
            require([update accessibilityPerformPress], "start conflicting update");
            break;
        case 1:
            if (!hasText(view, @"更新到 HEAD")) return;
            require([update accessibilityPerformPress], "confirm conflicting update");
            break;
        case 2:
            if (!result || !review || !checked) return;
            require(hasText(view, @"工作副本 r10") && hasText(view, @"1 个待解决冲突") &&
                    hasText(view, @"limit = 5") && hasText(view, @"limit = 8") &&
                    hasText(view, @"limit = 12"), "missing merge inputs");
            require([[result accessibilityValue] containsString:@"<<<<<<<"] &&
                    ![review isAccessibilityEnabled] && ![checked isAccessibilityEnabled] &&
                    [[review accessibilityHelp] containsString:@"清除残留标记"], "unresolved markers");
            [result setAccessibilityValue:merged];
            break;
        case 3:
            if (![[result accessibilityValue] isEqual:merged] || ![checked isAccessibilityEnabled]) return;
            require(![review isAccessibilityEnabled] && [checked accessibilityPerformPress],
                    "review must be mandatory");
            break;
        case 4:
        case 6:
            if (![review isAccessibilityEnabled]) return;
            require([[checked accessibilityValue] isEqual:@1] && [review accessibilityPerformPress],
                    "review merged file");
            break;
        case 5:
        case 7: {
            if (!save || !hasText(view, @"确认合并结果")) return;
            require(hasText(view, @"src/Logic.cs") && hasText(view, @"limit = 10") &&
                    hasText(view, @"不自动提交"), "merge confirmation scope");
            NSString *file = [NSProcessInfo.processInfo.arguments[1] stringByAppendingPathComponent:@"src/Logic.cs"];
            NSString *contents = [NSString stringWithContentsOfFile:file encoding:NSUTF8StringEncoding error:nil];
            require([contents containsString:@"<<<<<<<"] && ![contents isEqual:merged], "premature merge write");
            id button = phase == 5 ? findControl(view, @"AXButton", @"取消") : save;
            require([button accessibilityPerformPress], "cancel or accept reviewed merge");
            break;
        }
        case 8:
            if (!hasText(view, @"已解决，请检查本地改动") || !hasText(view, @"limit = 10")) return;
            require(!result && !review && !save, "merge sheet still open");
            finish();
            return;
    }
    phase++;
}

static void revert(NSView *view) {
    id preview = findControl(view, @"AXButton", @"Logic.cs");
    id cancel = findControl(view, @"AXButton", @"取消");
    id confirm = findControl(view, @"AXButton", @"确认还原");
    id proceed = findControl(view, @"AXButton", @"继续…");
    static int attempt;
    switch (phase) {
        case 0:
            if (!preview || ![preview isAccessibilityEnabled]) return;
            [NSNotificationCenter.defaultCenter postNotificationName:NSWindowDidBecomeKeyNotification object:view.window];
            require([preview accessibilityPerformPress], "select merged file");
            break;
        case 1:
            if (!hasText(view, @"limit = 10") || !hasText(view, @"limit = 12")) return;
            key(view, 109, @"\uF70D", NSEventModifierFlagShift | NSEventModifierFlagFunction);
            break;
        case 2: {
            if (!findControl(view, @"AXButton", @"仅提交此项")) return;
            id action = findControl(view, @"AXButton", @"还原…");
            require([action accessibilityPerformPress], "revert from file menu");
            break;
        }
        case 3:
            if (!proceed || !hasText(view, @"复核还原范围")) return;
            require(!confirm && hasText(view, @"src/Logic.cs") && hasText(view, @"不保留备份") &&
                    hasText(view, @"1 条路径受影响") && hasText(view, @"3 项其他改动"), "revert scope");
            require([(attempt == 0 ? cancel : proceed) accessibilityPerformPress], "first revert review");
            if (!attempt) phase++;
            break;
        case 4:
            if (!confirm || !hasText(view, @"最后确认") || ![cancel isAccessibilityFocused]) return;
            require(![confirm isAccessibilityFocused] && hasText(view, @"src/Logic.cs") &&
                    hasText(view, @"不可撤销"), "unsafe final revert focus");
            if (attempt == 1) key(view, 36, @"\r", 0);
            else require([confirm accessibilityPerformPress], "explicit revert");
            break;
        case 5: {
            if (!findControl(view, @"AXButton", @"提交  ")) return;
            if (attempt < 2) {
                NSString *file = [NSProcessInfo.processInfo.arguments[1] stringByAppendingPathComponent:@"src/Logic.cs"];
                NSData *original = [@"class Logic { int limit = 10; }\n" dataUsingEncoding:NSUTF8StringEncoding];
                require([[NSData dataWithContentsOfFile:file] isEqual:original], "revert cancelled but file changed");
                attempt++;
                phase = 1;
                return;
            }
            if (hasText(view, @"还原完成") && !preview) finish();
            return;
        }
    }
    phase++;
}

static void fileTree(NSView *view) {
    id expand = findControl(view, @"AXButton", @"展开 src");
    id collapse = findControl(view, @"AXButton", @"折叠 src");
    id child = findControl(view, @"AXButton", @"Logic.cs");
    id selected = findControl(view, @"AXCheckBox", @"src/Logic.cs");
    id submit = findControl(view, @"AXButton", @"提交  ");
    switch (phase) {
        case 0:
            if (!hasText(view, @"speed = 2")) return;
            // AppKit presents a selectable navigation button as an AXCheckBox.
            require([findControl(view, @"AXCheckBox", @"文件树") accessibilityPerformPress], "open tree");
            break;
        case 1:
            if (!expand) return;
            require(!child && !selected && !collapse, "initial branch was already open");
            require([expand accessibilityPerformPress], "expand src");
            break;
        case 2: {
            if (!child || !collapse || !selected) return;
            id parent = findControl(view, @"AXButton", @"src\n");
            require(parent && NSMinX([parent accessibilityFrame]) < NSMinX([child accessibilityFrame]),
                    "bad file indentation");
            require([[selected accessibilityValue] isEqual:@0] && [child accessibilityPerformPress],
                    "preview changed selection");
            break;
        }
        case 3:
            if (!hasText(view, @"limit = 5") || !hasText(view, @"limit = 8")) return;
            require([[submit accessibilityTitle] isEqual:@"提交  0"] &&
                    [selected accessibilityPerformPress], "check tree file");
            break;
        case 4:
            if (![[submit accessibilityTitle] isEqual:@"提交  1"]) return;
            require([collapse accessibilityPerformPress], "collapse src");
            break;
        case 5:
            if (!expand || !hasText(view, @"已选隐藏 1")) return;
            require(!child && !selected && !hasText(view, @"limit = 8") &&
                    [[submit accessibilityTitle] isEqual:@"提交  1"], "hidden selection or stale preview");
            require([expand accessibilityPerformPress], "reopen src");
            break;
        case 6:
            if (!collapse || !child || ![[selected accessibilityValue] isEqual:@1]) return;
            require([findControl(view, @"AXButton", @"刷新") accessibilityPerformPress], "refresh tree");
            break;
        case 7:
            if (!collapse || !child || ![[selected accessibilityValue] isEqual:@1]) return;
            require([submit accessibilityPerformPress], "open selected file in review");
            break;
        case 8:
            if (!findControl(view, @"AXTextArea", nil)) return;
            require([[selected accessibilityValue] isEqual:@1] &&
                    [findControl(view, @"AXButton", @"取消") accessibilityPerformPress], "cancel tree review");
            break;
        case 9:
            if (!collapse || !child || !submit) return;
            require([[submit accessibilityTitle] isEqual:@"提交  1"] &&
                    [[selected accessibilityValue] isEqual:@1], "tree changed after cancelling");
            finish();
            return;
    }
    phase++;
}

static void advance(void) {
    if (phase < 0) return;
    if (NSApp.modalWindow && pickerTarget) return selectTestFolder();
    NSView *view = NSApp.mainWindow.contentView ?: NSApp.windows.firstObject.contentView;
    if (!view) return;
    if ([scenario hasPrefix:@"picker"]) return openPanel(view);
    if ([scenario isEqual:@"keyboard"]) return keyboard(view);
    if ([scenario isEqual:@"tree"]) return fileTree(view);
    if ([scenario isEqual:@"conflict"]) return conflict(view);
    if ([scenario isEqual:@"revert"]) return revert(view);
    if ([scenario isEqual:@"update"]) return updateCopy(view);
    if (![scenario isEqual:@"commit"]) return checkout(view);
    id check = findControl(view, @"AXCheckBox", @"Player.cs");
    id other = findControl(view, @"AXCheckBox", @"src/Logic.cs");
    id submit = findControl(view, @"AXButton", @"提交  ");
    id note = findControl(view, @"AXTextArea", nil);
    id review = findControl(view, @"AXButton", @"复核路径");
    id<NSTextInputClient> client = (id<NSTextInputClient>)view;
    NSRange replace = NSMakeRange(NSNotFound, 0);
    switch (phase) {
        case 0: {
            if (!check || !submit || !hasText(view, @"speed = 1") || !hasText(view, @"speed = 2")) return;
            id preview = findControl(view, @"AXButton", @"Player.cs");
            id untracked = findControl(view, @"AXCheckBox", @"scratch.cs");
            require(preview && [[preview accessibilityHelp] containsString:@"当前预览"], "preview role and help");
            require([[check accessibilityTitle] isEqual:@"Player.cs · 修改"] &&
                    [[check accessibilityValue] isEqual:@0], "unchecked Player.cs");
            require(untracked && ![untracked isAccessibilityEnabled] &&
                    [[untracked accessibilityHelp] containsString:@"加入版本控制"], "untracked reason");
            puts("AXButton Player.cs preview, AXCheckBox Player.cs unchecked, untracked help OK");
            require([check accessibilityPerformPress], "check Player.cs");
            break;
        }
        case 1:
            if (![[submit accessibilityTitle] isEqual:@"提交  1"]) return;
            require([[check accessibilityValue] isEqual:@1], "selection not reflected");
            require([[other accessibilityValue] isEqual:@0] && [other accessibilityPerformPress], "select second change");
            break;
        case 2:
            if (![[submit accessibilityTitle] isEqual:@"提交  2"]) return;
            require([[check accessibilityValue] isEqual:@1] && [[other accessibilityValue] isEqual:@1],
                    "independent checkbox values");
            require([other accessibilityPerformPress], "clear second change");
            break;
        case 3:
            if (![[submit accessibilityTitle] isEqual:@"提交  1"]) return;
            require([[check accessibilityValue] isEqual:@1] && [[other accessibilityValue] isEqual:@0],
                    "selection after clearing one change");
            require([submit accessibilityPerformPress], "open commit sheet");
            break;
        case 4: {
            if (!note || !review || !check) return;
            id sheet = findControl(view, @"AXWindow", nil);
            require(sheet && [sheet isAccessibilityModal] && !submit, "modal isolation");
            require([[check accessibilityValue] isEqual:@1], "sheet selection");
            require(![review isAccessibilityEnabled] &&
                    [[review accessibilityHelp] containsString:@"填写提交说明"], "empty message");
            require([[note accessibilityTitle] containsString:@"提交说明"], "commit message label");
            [note setAccessibilityFocused:YES];
            puts("AX modal isolated, checked selection and disabled review reason OK");
            break;
        }
        case 5:
            [client setMarkedText:@"zhong" selectedRange:NSMakeRange(5, 0) replacementRange:replace];
            break;
        case 6: {
            if (![client hasMarkedText]) return;
            if (![[note accessibilityValue] isEqual:@"zhong"]) return;
            NSRect r = [client firstRectForCharacterRange:NSMakeRange(0, 0) actualRange:NULL];
            require(NSIntersectsRect(r, view.window.frame) && r.size.height > 0, "candidate position");
            [client insertText:@"中" replacementRange:replace];
            [client unmarkText];
            break;
        }
        case 7:
            if (![[note accessibilityValue] isEqual:@"中"] || ![review isAccessibilityEnabled]) return;
            require(!submit && [[check accessibilityValue] isEqual:@1], "composition changed selection");
            puts("NSTextInputClient marked text, candidate location and single Chinese commit OK");
            require([findControl(view, @"AXButton", @"取消") accessibilityPerformPress], "cancel sheet");
            break;
        case 8:
            if (!submit || review || !check) return;
            require([[check accessibilityValue] isEqual:@1], "original selection");
            require([submit accessibilityPerformPress], "reopen commit");
            break;
        case 9:
            if (!review || ![[note accessibilityValue] isEqual:@"中"]) return;
            require([review accessibilityPerformPress], "review commit");
            break;
        case 10: {
            id commit = findControl(view, @"AXButton", @"确认提交");
            if (!commit || !hasText(view, @"复核提交")) return;
            require(hasText(view, @"Player.cs") && hasText(view, @"1 条路径受影响") &&
                    hasText(view, @"4 项其他改动"), "unexpected impact list");
            require([commit accessibilityPerformPress], "confirm commit");
            break;
        }
        case 11:
            if (!hasText(view, @"混合版本 r7–r8") || ![[submit accessibilityTitle] isEqual:@"提交  0"]) return;
            require(!check && other, "unexpected remaining files");
            finish();
            return;
    }
    phase++;
}

__attribute__((constructor)) static void installLab(void) {
    const char *home = getenv("VSCTREE_HOME");
    if (!getenv("VSCTREE_MAC_LAB") || !home) return;
    NSString *marker = [[NSString stringWithUTF8String:home] stringByAppendingPathComponent:@"appkit-lab"];
    if (![NSFileManager.defaultManager fileExistsAtPath:marker]) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        scenario = NSProcessInfo.processInfo.environment[@"VSCTREE_MAC_LAB"];
        if (NSProcessInfo.processInfo.environment[@"LAB_SOURCE"]) setInitialFolder();
        __block int ticks = 0;
        NSTimer *timer = [NSTimer timerWithTimeInterval:0.15 repeats:YES block:^(NSTimer *timer) {
            if (++ticks > 135) {
                fprintf(stderr, "AppKit timeout in %s phase %d\n", scenario.UTF8String, phase);
                exit(1);
            }
            advance();
        }];
        [NSRunLoop.mainRunLoop addTimer:timer forMode:NSDefaultRunLoopMode];
        [NSRunLoop.mainRunLoop addTimer:timer forMode:NSModalPanelRunLoopMode];
    });
}
