# Lua API оригинала — задача №179

Источник: регистрации постоянного `../retruxxextra/lib`; каталог обновляет `tools/audit_lua_api.py --write-manifest`.

80 глобальных имён и 314 экспортов методов имеют обработчики. Тест `native_original_export_catalog_has_class_handlers` проверяет доступность на соответствующих классах. Отсутствующих имён в этом каталоге: **0**.

Колонка «новое имя» сравнивает строковые имена с исходным dev `c158d35`: это воспроизводимая проверка добавления имени, а не утверждение, что старые обработчики были полными. Существовавшие методы тоже дополнены: свойства, оружие, тела, импульсы, профиль, фабрика, части ИИ и сохранения.

Доступность всех имён не означает побайтового соответствия всех результатов оригинальному exe. Проверки: 290 тестов, шесть карт без окна, создание/удаление узлов, смена оружия игрока и ИИ, запись и повторная загрузка состояния оружия. Живое окно и звук не проверены. Диагностика использует данные нового движка; GetChild выдаёт Lua-ошибку вместо исходного assert. Неполная семантика типов AIParam и отдельных сценовых/фабричных объектов перечислена ниже, чтобы не выдавать наличие обработчика за полную совместимость.

## Глобальные функции и методы

| Тип | Имя | Новое имя |
|---|---|---|
| GLOBAL | `AddCurrentPointToCinematicPath` | да |
| GLOBAL | `AddFadingMsgByStrIdFormatted` | нет (проверено/дополнено) |
| GLOBAL | `AddFadingMsgFormatted` | нет (проверено/дополнено) |
| GLOBAL | `AddImportantFadingMsgByStrIdFormatted` | нет (проверено/дополнено) |
| GLOBAL | `AddImportantFadingMsgFormatted` | нет (проверено/дополнено) |
| GLOBAL | `AddToCinematic` | нет (проверено/дополнено) |
| GLOBAL | `Assert` | нет (проверено/дополнено) |
| GLOBAL | `CVector` | нет (проверено/дополнено) |
| GLOBAL | `ChangeMode` | нет (проверено/дополнено) |
| GLOBAL | `CinematicPathDump` | да |
| GLOBAL | `CreateEffectInsertedInRemove` | нет (проверено/дополнено) |
| GLOBAL | `CreateEffectTTLed` | нет (проверено/дополнено) |
| GLOBAL | `CreateNodeInsertedInRemove` | да |
| GLOBAL | `CreateNodeTTLed` | да |
| GLOBAL | `CreateObjectByClassName` | да |
| GLOBAL | `DisableCinematicDebug` | да |
| GLOBAL | `DumpOpenFiles` | да |
| GLOBAL | `DumpPhysicInfo` | да |
| GLOBAL | `DumpSceneGraph` | да |
| GLOBAL | `DumpSoundInfo` | да |
| GLOBAL | `EXECUTE_SCRIPT` | нет (проверено/дополнено) |
| GLOBAL | `EnableCinematicDebug` | да |
| GLOBAL | `EndCinematic` | нет (проверено/дополнено) |
| GLOBAL | `GET_GLOBAL_OBJECT` | нет (проверено/дополнено) |
| GLOBAL | `GetCameraPos` | нет (проверено/дополнено) |
| GLOBAL | `GetCameraZoom` | да |
| GLOBAL | `GetCinematic` | нет (проверено/дополнено) |
| GLOBAL | `GetComputerName` | да |
| GLOBAL | `GetGameSpeed` | да |
| GLOBAL | `GetMaxTimescale` | да |
| GLOBAL | `GetMinTimescale` | да |
| GLOBAL | `GetNodeByName` | да |
| GLOBAL | `GetNormalTimescale` | да |
| GLOBAL | `GetProfileBloom` | да |
| GLOBAL | `GetProfileMotionBlur` | да |
| GLOBAL | `GetProfileMotionBlurAlpha` | да |
| GLOBAL | `InsertCurrentPointToCinematicPath` | да |
| GLOBAL | `IsPlayingCampaign` | да |
| GLOBAL | `LOG` | нет (проверено/дополнено) |
| GLOBAL | `MinimapAddMark` | да |
| GLOBAL | `MinimapDelMark` | да |
| GLOBAL | `MoveCurrentCinematicPointToCamera` | да |
| GLOBAL | `PassToMap` | нет (проверено/дополнено) |
| GLOBAL | `PauseRadio` | нет (проверено/дополнено) |
| GLOBAL | `PlayCustomMusic` | нет (проверено/дополнено) |
| GLOBAL | `PlayVideo` | нет (проверено/дополнено) |
| GLOBAL | `Quaternion` | нет (проверено/дополнено) |
| GLOBAL | `RemoveCurrentCinematicPoint` | да |
| GLOBAL | `RemoveNode` | да |
| GLOBAL | `ResetFogOfWar` | да |
| GLOBAL | `ResumeRadio` | нет (проверено/дополнено) |
| GLOBAL | `SetBelongColor` | да |
| GLOBAL | `SetCameraAngle` | да |
| GLOBAL | `SetCameraBehindPlayerVehicle` | нет (проверено/дополнено) |
| GLOBAL | `SetCameraDirectionToObj` | нет (проверено/дополнено) |
| GLOBAL | `SetCameraPos` | нет (проверено/дополнено) |
| GLOBAL | `SetCameraZoom` | да |
| GLOBAL | `SetCinematicCinemaPanel` | нет (проверено/дополнено) |
| GLOBAL | `SetCinematicFadeParams` | нет (проверено/дополнено) |
| GLOBAL | `SetCinematicPoint` | да |
| GLOBAL | `SetCoordinateForQuest` | нет (проверено/дополнено) |
| GLOBAL | `SetGameSpeed` | нет (проверено/дополнено) |
| GLOBAL | `SetMaxTimescale` | да |
| GLOBAL | `SetMinTimescale` | да |
| GLOBAL | `SetNormalTimescale` | да |
| GLOBAL | `SetProfileBloom` | да |
| GLOBAL | `SetProfileMotionBlur` | да |
| GLOBAL | `SetProfileMotionBlurAlpha` | да |
| GLOBAL | `SetSpellBookCheated` | да |
| GLOBAL | `SetWeather` | нет (проверено/дополнено) |
| GLOBAL | `ShowDeathMenu` | нет (проверено/дополнено) |
| GLOBAL | `ShowHostileVehicles` | нет (проверено/дополнено) |
| GLOBAL | `StartRendering` | да |
| GLOBAL | `StopPlayingCustomMusic` | нет (проверено/дополнено) |
| GLOBAL | `UpdateCinematic` | нет (проверено/дополнено) |
| GLOBAL | `UpdateWeather` | нет (проверено/дополнено) |
| GLOBAL | `VTunePause` | да |
| GLOBAL | `VTuneResume` | да |
| GLOBAL | `_ALERT` | нет (проверено/дополнено) |
| GLOBAL | `tostring` | нет (проверено/дополнено) |
| METHOD | `AIManager:CreateNewDecisionMatrix` | нет (проверено/дополнено) |
| METHOD | `AIManager:LoadMatrix` | нет (проверено/дополнено) |
| METHOD | `Boss02:NextState` | нет (проверено/дополнено) |
| METHOD | `Boss02:SetJustMovedContainerToBlock` | нет (проверено/дополнено) |
| METHOD | `Boss03:NoticePlayer` | нет (проверено/дополнено) |
| METHOD | `Boss03:StartMoving` | нет (проверено/дополнено) |
| METHOD | `Boss03:StartPlacingDrone` | нет (проверено/дополнено) |
| METHOD | `Boss04:NextState` | нет (проверено/дополнено) |
| METHOD | `Boss04Drone:SetCustomControl` | нет (проверено/дополнено) |
| METHOD | `BossMetalArm:Die` | нет (проверено/дополнено) |
| METHOD | `BreakableObject:SetDestroyed` | нет (проверено/дополнено) |
| METHOD | `BreakableObject:SetEnabled` | нет (проверено/дополнено) |
| METHOD | `CinemaPanel:AddMessage` | нет (проверено/дополнено) |
| METHOD | `CinemaPanel:ClearMessages` | нет (проверено/дополнено) |
| METHOD | `Cinematic:FlyAround` | нет (проверено/дополнено) |
| METHOD | `Cinematic:GetFolder` | да |
| METHOD | `Cinematic:InPlay` | нет (проверено/дополнено) |
| METHOD | `Cinematic:Load` | нет (проверено/дополнено) |
| METHOD | `Cinematic:LoadDefaults` | нет (проверено/дополнено) |
| METHOD | `Cinematic:Play` | нет (проверено/дополнено) |
| METHOD | `Cinematic:PlayFromPoint` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetAim` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetAimToID` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetBaseToId` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetFolder` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetLerpFromPreviousItem` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetLookTo` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetPath` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetPathFromPos` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetRelativePoints` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetRelativeRotations` | нет (проверено/дополнено) |
| METHOD | `Cinematic:SetWaitWhenStop` | нет (проверено/дополнено) |
| METHOD | `Cinematic:StartCinematic` | нет (проверено/дополнено) |
| METHOD | `Cinematic:Stop` | нет (проверено/дополнено) |
| METHOD | `CinematicMover:SetObjAndPath` | нет (проверено/дополнено) |
| METHOD | `ComplexPhysicObj:CanPartBeAttached` | нет (проверено/дополнено) |
| METHOD | `ComplexPhysicObj:GetPartByName` | да |
| METHOD | `ComplexPhysicObj:SetNewPart` | нет (проверено/дополнено) |
| METHOD | `ComplexPhysicObj:SetPartByName` | да |
| METHOD | `ComplexPhysicObj:TakeOffPart` | да |
| METHOD | `ConversationWnd:EndConversation` | нет (проверено/дополнено) |
| METHOD | `ConversationWnd:GetCurrentDynamicQuest` | нет (проверено/дополнено) |
| METHOD | `ConversationWnd:ShowDynamicQuestsMenu` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:AddCommand` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:AddDefaultStateParam` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:AddSignal` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:AddState` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:AddSublevel` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:AddTemporaryParam` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:ClearTemporaryParams` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:FitMatrix` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:SetDefaultState` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:SetExitState` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:SetRetValueInterpretation` | нет (проверено/дополнено) |
| METHOD | `DecisionMatrix:SetSaveStackFlag` | нет (проверено/дополнено) |
| METHOD | `DummyObject:SetModelName` | нет (проверено/дополнено) |
| METHOD | `DynamicQuest:GetReward` | нет (проверено/дополнено) |
| METHOD | `DynamicQuest:Take` | нет (проверено/дополнено) |
| METHOD | `GameImpulse:BindKey1` | нет (проверено/дополнено) |
| METHOD | `GameImpulse:BindKey2` | нет (проверено/дополнено) |
| METHOD | `GameImpulse:BindKey3` | нет (проверено/дополнено) |
| METHOD | `GameImpulse:LoadFromDefaults` | да |
| METHOD | `GameImpulse:LoadFromProfile` | да |
| METHOD | `GameImpulse:SaveToDefaults` | да |
| METHOD | `GameImpulse:SaveToProfile` | да |
| METHOD | `GameImpulse:UnbindAll` | нет (проверено/дополнено) |
| METHOD | `GameImpulse:UnbindKey1` | да |
| METHOD | `GameImpulse:UnbindKey2` | да |
| METHOD | `GameImpulse:UnbindKey3` | да |
| METHOD | `GeomRepository:AddItems` | да |
| METHOD | `GeomRepository:CanPlaceItems` | да |
| METHOD | `GeomRepository:HasAmountOfItems` | да |
| METHOD | `GeomRepository:RemoveItems` | да |
| METHOD | `Gun:GetChargeState` | да |
| METHOD | `Gun:GetShellsInCurrentCharge` | да |
| METHOD | `Gun:GetShellsInPool` | да |
| METHOD | `Gun:SetChargeState` | да |
| METHOD | `Gun:SetShellsInCurrentCharge` | да |
| METHOD | `Gun:SetShellsInPool` | да |
| METHOD | `HelpManager:EnableAutoHelp` | нет (проверено/дополнено) |
| METHOD | `HelpManager:IsAutoHelpEnabled` | нет (проверено/дополнено) |
| METHOD | `HelpManager:ResetAutoHelp` | нет (проверено/дополнено) |
| METHOD | `HelpManager:ShowHelp` | нет (проверено/дополнено) |
| METHOD | `IConsole:Clear` | нет (проверено/дополнено) |
| METHOD | `IConsole:InputLine` | нет (проверено/дополнено) |
| METHOD | `IConsole:PrintF` | нет (проверено/дополнено) |
| METHOD | `IConsole:SetScreenSize` | нет (проверено/дополнено) |
| METHOD | `IConsole:Toggle` | нет (проверено/дополнено) |
| METHOD | `IConsole:executeCommand` | нет (проверено/дополнено) |
| METHOD | `InfectionZone:IsPlayerInside` | нет (проверено/дополнено) |
| METHOD | `InfectionZone:ResetTimeOut` | нет (проверено/дополнено) |
| METHOD | `JournalWnd:AddBook` | нет (проверено/дополнено) |
| METHOD | `JournalWnd:AddClanToEncyclopaedia` | нет (проверено/дополнено) |
| METHOD | `JournalWnd:AddHistory` | нет (проверено/дополнено) |
| METHOD | `JournalWnd:AddPrototypeToEncyclopaedia` | нет (проверено/дополнено) |
| METHOD | `JournalWnd:BookExists` | нет (проверено/дополнено) |
| METHOD | `JournalWnd:ShowAllInEncyclopaedia` | нет (проверено/дополнено) |
| METHOD | `Level:GetLandSize` | нет (проверено/дополнено) |
| METHOD | `Level:GetLevelName` | нет (проверено/дополнено) |
| METHOD | `LevelInfoManager:AddKnownLevel` | нет (проверено/дополнено) |
| METHOD | `LevelInfoManager:AddVisibilityCircleForLevel` | нет (проверено/дополнено) |
| METHOD | `LevelInfoManager:AddVisibilityRectForLevel` | нет (проверено/дополнено) |
| METHOD | `LevelInfoManager:ClearVisibilityMapForLevel` | нет (проверено/дополнено) |
| METHOD | `LevelInfoManager:IsLevelKnown` | нет (проверено/дополнено) |
| METHOD | `LevelInfoManager:IsLevelVisited` | нет (проверено/дополнено) |
| METHOD | `MainGameInterfaceWnd:SetupForBoss` | нет (проверено/дополнено) |
| METHOD | `MotherPanel:LeaveTown` | нет (проверено/дополнено) |
| METHOD | `MsgManager:ShowMsgBox` | нет (проверено/дополнено) |
| METHOD | `NPCMotionController:getVehicleUnderControl` | нет (проверено/дополнено) |
| METHOD | `NPCMotionController:setVehicleUnderControl` | нет (проверено/дополнено) |
| METHOD | `Npc:GetSpokenCount` | нет (проверено/дополнено) |
| METHOD | `Npc:HasDynamicQuests` | нет (проверено/дополнено) |
| METHOD | `Npc:HasNotTakenDynamicQuests` | нет (проверено/дополнено) |
| METHOD | `Npc:SetSpokenCount` | нет (проверено/дополнено) |
| METHOD | `Obj:AddChild` | нет (проверено/дополнено) |
| METHOD | `Obj:AddModifier` | нет (проверено/дополнено) |
| METHOD | `Obj:ApplyAffixByName` | нет (проверено/дополнено) |
| METHOD | `Obj:GetBelong` | нет (проверено/дополнено) |
| METHOD | `Obj:GetChild` | да |
| METHOD | `Obj:GetId` | нет (проверено/дополнено) |
| METHOD | `Obj:GetParent` | нет (проверено/дополнено) |
| METHOD | `Obj:GetProperty` | нет (проверено/дополнено) |
| METHOD | `Obj:GetPropertyById` | да |
| METHOD | `Obj:GetPropertyId` | да |
| METHOD | `Obj:GetSchwarz` | да |
| METHOD | `Obj:IsAlive` | нет (проверено/дополнено) |
| METHOD | `Obj:Remove` | нет (проверено/дополнено) |
| METHOD | `Obj:Send` | да |
| METHOD | `Obj:SetBelong` | нет (проверено/дополнено) |
| METHOD | `Obj:SetNameFromScript` | нет (проверено/дополнено) |
| METHOD | `Obj:SetProperty` | нет (проверено/дополнено) |
| METHOD | `Obj:SetPropertyById` | да |
| METHOD | `Obj:StackClose` | нет (проверено/дополнено) |
| METHOD | `Obj:StackLoop` | нет (проверено/дополнено) |
| METHOD | `Obj:StackOpen` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:AllowSave` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:CreateNewObject` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:Dump` | да |
| METHOD | `ObjContainer:DumpPhysicInfo` | да |
| METHOD | `ObjContainer:Get24HourTime` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:GetEntityByObjId` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:GetEntityByObjName` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:GetGameTime` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:GetHeight` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:GetPrototypeId` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:GetTolerance` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:IncTolerance` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:IsSaveAllowed` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:MessageBox` | да |
| METHOD | `ObjContainer:PauseGameTime` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:SetGameTime` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:SetTolerance` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:UnpauseGameTime` | нет (проверено/дополнено) |
| METHOD | `ObjContainer:size` | да |
| METHOD | `Object:GetClassName` | нет (проверено/дополнено) |
| METHOD | `Object:GetName` | нет (проверено/дополнено) |
| METHOD | `Object:GetRefCount` | да |
| METHOD | `Object:IsKindOf` | да |
| METHOD | `PhysicObj:GetAngularVelocity` | да |
| METHOD | `PhysicObj:GetDirection` | да |
| METHOD | `PhysicObj:GetLinearVelocity` | нет (проверено/дополнено) |
| METHOD | `PhysicObj:GetPosition` | нет (проверено/дополнено) |
| METHOD | `PhysicObj:GetRotation` | нет (проверено/дополнено) |
| METHOD | `PhysicObj:GetSkin` | нет (проверено/дополнено) |
| METHOD | `PhysicObj:IsVisible` | да |
| METHOD | `PhysicObj:SetAngularVelocity` | да |
| METHOD | `PhysicObj:SetDirection` | нет (проверено/дополнено) |
| METHOD | `PhysicObj:SetLinearVelocity` | нет (проверено/дополнено) |
| METHOD | `PhysicObj:SetPosition` | нет (проверено/дополнено) |
| METHOD | `PhysicObj:SetRotation` | нет (проверено/дополнено) |
| METHOD | `PhysicObj:SetSkin` | нет (проверено/дополнено) |
| METHOD | `PhysicObj:SetUpdatingByODE` | да |
| METHOD | `PhysicUnit:AddWalkPathByName` | нет (проверено/дополнено) |
| METHOD | `PhysicUnit:SetWalkPathByName` | нет (проверено/дополнено) |
| METHOD | `Player:AddItemsToRepository` | нет (проверено/дополнено) |
| METHOD | `Player:AddMoney` | нет (проверено/дополнено) |
| METHOD | `Player:AddQuestItem` | нет (проверено/дополнено) |
| METHOD | `Player:CanPlaceItemsToRepository` | нет (проверено/дополнено) |
| METHOD | `Player:GetFuel` | нет (проверено/дополнено) |
| METHOD | `Player:GetHealth` | нет (проверено/дополнено) |
| METHOD | `Player:GetMaxFuel` | нет (проверено/дополнено) |
| METHOD | `Player:GetMaxHealth` | нет (проверено/дополнено) |
| METHOD | `Player:GetMoney` | нет (проверено/дополнено) |
| METHOD | `Player:GetVehicle` | нет (проверено/дополнено) |
| METHOD | `Player:HasAmountOfItemsInRepository` | нет (проверено/дополнено) |
| METHOD | `Player:IsQuestItemPresent` | нет (проверено/дополнено) |
| METHOD | `Player:RemoveItemsFromRepository` | нет (проверено/дополнено) |
| METHOD | `Player:RemoveQuestItem` | нет (проверено/дополнено) |
| METHOD | `QuestStateManager:CanQuestBeGiven` | нет (проверено/дополнено) |
| METHOD | `QuestStateManager:CompleteQuest` | нет (проверено/дополнено) |
| METHOD | `QuestStateManager:CompleteQuestIfTaken` | нет (проверено/дополнено) |
| METHOD | `QuestStateManager:FailQuest` | нет (проверено/дополнено) |
| METHOD | `QuestStateManager:FailQuestIfTaken` | нет (проверено/дополнено) |
| METHOD | `QuestStateManager:IsQuestComplete` | нет (проверено/дополнено) |
| METHOD | `QuestStateManager:IsQuestFailed` | нет (проверено/дополнено) |
| METHOD | `QuestStateManager:IsQuestTaken` | нет (проверено/дополнено) |
| METHOD | `QuestStateManager:TakeQuest` | нет (проверено/дополнено) |
| METHOD | `RadarWnd:AllowDistances` | нет (проверено/дополнено) |
| METHOD | `RadarWnd:AllowNavPoints` | нет (проверено/дополнено) |
| METHOD | `RadarWnd:AllowTurrets` | нет (проверено/дополнено) |
| METHOD | `RadarWnd:AllowVehicles` | нет (проверено/дополнено) |
| METHOD | `RadarWnd:SetScanRadius` | нет (проверено/дополнено) |
| METHOD | `RadarWnd:SetTest` | да |
| METHOD | `RepliesManager:Init` | нет (проверено/дополнено) |
| METHOD | `RepliesManager:SetConditionValue` | нет (проверено/дополнено) |
| METHOD | `SavesManager:AutoSave` | нет (проверено/дополнено) |
| METHOD | `SgNode:GetOrigin` | да |
| METHOD | `SgNodeObj:GetPosition` | нет (проверено/дополнено) |
| METHOD | `SgNodeObj:GetRotation` | нет (проверено/дополнено) |
| METHOD | `SgNodeObj:GetScale` | да |
| METHOD | `SgNodeObj:SetPosition` | нет (проверено/дополнено) |
| METHOD | `SgNodeObj:SetRotation` | нет (проверено/дополнено) |
| METHOD | `SgNodeObj:SetScale` | нет (проверено/дополнено) |
| METHOD | `SgNodeObj:SetSgNode` | нет (проверено/дополнено) |
| METHOD | `SimplePhysicObj:SetMass` | да |
| METHOD | `SimplePhysicObj:SetNextForAnimation` | нет (проверено/дополнено) |
| METHOD | `SimplePhysicObj:SetNodeAction` | нет (проверено/дополнено) |
| METHOD | `Static2DPath:GetCount` | нет (проверено/дополнено) |
| METHOD | `Static2DPath:GetX` | да |
| METHOD | `Static2DPath:GetY` | да |
| METHOD | `Static2DPath:Push` | да |
| METHOD | `Static2DPath:Remove` | нет (проверено/дополнено) |
| METHOD | `Submarine:InitPosition` | да |
| METHOD | `Submarine:StartMotionToPort` | да |
| METHOD | `TalkWithNpcDlg:Hide` | нет (проверено/дополнено) |
| METHOD | `TalkWithNpcDlg:Show` | нет (проверено/дополнено) |
| METHOD | `Team:GetNumVehicles` | нет (проверено/дополнено) |
| METHOD | `Team:GetVehicle` | нет (проверено/дополнено) |
| METHOD | `Team:HoldFire` | нет (проверено/дополнено) |
| METHOD | `Team:SetDestination` | нет (проверено/дополнено) |
| METHOD | `Team:_AdjustBehaviour` | нет (проверено/дополнено) |
| METHOD | `Town:GetOpenGateToPlayer` | нет (проверено/дополнено) |
| METHOD | `Town:IsRuined` | нет (проверено/дополнено) |
| METHOD | `Town:SetOpenGateToPlayer` | нет (проверено/дополнено) |
| METHOD | `Town:SetRuined` | нет (проверено/дополнено) |
| METHOD | `Town:SpawnCaravanToLocation` | да |
| METHOD | `TownDlg:IsTownWithConditionalClosing` | нет (проверено/дополнено) |
| METHOD | `TownDlg:SetConditionalClosingForTown` | нет (проверено/дополнено) |
| METHOD | `Trigger:Activate` | нет (проверено/дополнено) |
| METHOD | `Trigger:AddEvent` | нет (проверено/дополнено) |
| METHOD | `Trigger:AddTriggeredObjectID` | нет (проверено/дополнено) |
| METHOD | `Trigger:Deactivate` | нет (проверено/дополнено) |
| METHOD | `Trigger:DelEvent` | да |
| METHOD | `Trigger:DelEventObj` | да |
| METHOD | `Trigger:GetCallEvent` | да |
| METHOD | `Trigger:GetCallObjId` | да |
| METHOD | `Trigger:GetCallObjName` | нет (проверено/дополнено) |
| METHOD | `Trigger:GetCount` | нет (проверено/дополнено) |
| METHOD | `Trigger:GetTriggeredObjectAmount` | нет (проверено/дополнено) |
| METHOD | `Trigger:GetTriggeredObjectID` | нет (проверено/дополнено) |
| METHOD | `Trigger:IncCount` | нет (проверено/дополнено) |
| METHOD | `Trigger:IsActivated` | нет (проверено/дополнено) |
| METHOD | `Trigger:SetVar` | нет (проверено/дополнено) |
| METHOD | `Trigger:Var` | нет (проверено/дополнено) |
| METHOD | `Vehicle:AddItemsToRepository` | нет (проверено/дополнено) |
| METHOD | `Vehicle:AddObjectToRepository` | нет (проверено/дополнено) |
| METHOD | `Vehicle:AttachTrailer` | нет (проверено/дополнено) |
| METHOD | `Vehicle:CanPlaceItemsToRepository` | нет (проверено/дополнено) |
| METHOD | `Vehicle:DetachTrailer` | нет (проверено/дополнено) |
| METHOD | `Vehicle:FireFromWeaponCustom` | да |
| METHOD | `Vehicle:FireFromWeaponCustom2` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetBasket` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetCabin` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetChassis` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetCruisingSpeed` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetCustomControlWeapons` | да |
| METHOD | `Vehicle:GetCustomControlWeaponsTarget` | да |
| METHOD | `Vehicle:GetCustomControlWeaponsTargetObj` | да |
| METHOD | `Vehicle:GetFuel` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetHealth` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetHorn` | да |
| METHOD | `Vehicle:GetMaxFuel` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetMaxHealth` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetMaxSpeed` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetMaxTorque` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetSize` | нет (проверено/дополнено) |
| METHOD | `Vehicle:GetSteer` | да |
| METHOD | `Vehicle:GetThrottle` | да |
| METHOD | `Vehicle:GetTrailer` | нет (проверено/дополнено) |
| METHOD | `Vehicle:HasAmountOfItemsInRepository` | нет (проверено/дополнено) |
| METHOD | `Vehicle:HoldFire` | нет (проверено/дополнено) |
| METHOD | `Vehicle:LimitMaxSpeed` | нет (проверено/дополнено) |
| METHOD | `Vehicle:PlaceToEndOfPath` | нет (проверено/дополнено) |
| METHOD | `Vehicle:RemoveItemsFromRepository` | нет (проверено/дополнено) |
| METHOD | `Vehicle:ResetForcedMaxTorque` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetCanBeDistractedFromMoving` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetCruisingSpeed` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetCustomControlEnabled` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetCustomControlWeapons` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetCustomControlWeaponsTarget` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetCustomControlWeaponsTargetObj` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetCustomLinearVelocity` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetExternalPathByName` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetForcedMaxTorque` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetGamePositionOnGround` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetHorn` | да |
| METHOD | `Vehicle:SetInvisible` | да |
| METHOD | `Vehicle:SetMaxSpeed` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetMaxTorque` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetRandomSkin` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetSteer` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetThrottle` | нет (проверено/дополнено) |
| METHOD | `Vehicle:SetVisible` | да |
| METHOD | `Vehicle:TakeOffAllGuns` | нет (проверено/дополнено) |
| METHOD | `Vehicle:TrailerExists` | нет (проверено/дополнено) |
| METHOD | `Vehicle:UnlimitMaxSpeed` | нет (проверено/дополнено) |
| METHOD | `Vehicle:getGodMode` | нет (проверено/дополнено) |
| METHOD | `Vehicle:getImmortalMode` | нет (проверено/дополнено) |
| METHOD | `Vehicle:setGodMode` | нет (проверено/дополнено) |
| METHOD | `Vehicle:setImmortalMode` | нет (проверено/дополнено) |
| METHOD | `WeaponGroupManager:RestoreWeaponGroups` | нет (проверено/дополнено) |
| METHOD | `WeaponGroupManager:SaveWeaponGroups` | нет (проверено/дополнено) |
| METHOD | `Workshop:GetRepositoryByType` | да |
| METHOD | `Workshop:GetRepositoryByTypename` | да |

## Значения userdata

| Класс:член |
|---|
| `AIParam:AsFloat` |
| `AIParam:AsID` |
| `AIParam:AsInt` |
| `AIParam:AsNumList` |
| `AIParam:AsRange` |
| `AIParam:AsString` |
| `AIParam:AsVector` |
| `AIParam:Cmp` |
| `AIParam:internalTag` |
| `CVector:cross` |
| `CVector:dot` |
| `CVector:internalTag` |
| `CVector:length` |
| `CVector:lengthSq` |
| `CVector:normalize` |
| `CVector:one` |
| `CVector:zero` |
| `Quaternion:FromAxisAngle` |
| `Quaternion:Identity` |
| `Quaternion:Norm` |
| `Quaternion:Normalize` |
| `Quaternion:RotX` |
| `Quaternion:RotY` |
| `Quaternion:RotZ` |
| `Quaternion:Zero` |
| `Quaternion:fromYPR` |
| `Quaternion:getConjugated` |
| `Quaternion:getInversed` |
| `Quaternion:internalTag` |

Дополнительно: CVector.x/y/z, Quaternion.x/y/z/w; метаметоды арифметики, сравнения, вызова и tostring. AIParam возвращается userdata, значения копируются при SetVar; в сейве поддерживаются вектор, quaternion и список ID.

## Свойства по имени и ID

| Класс | ID | Имя |
|---|---|---|
| Barricade | 67 | `Probability` |
| BulletLauncher | 31 | `Accuracy` |
| Cabin | 22 | `MaxTorque` |
| Cabin | 23 | `MaxSpeed` |
| Cabin | 24 | `FuelConsumption` |
| Cabin | 25 | `Control` |
| Chassis | 9 | `Fuel` |
| Chassis | 10 | `MaxFuel` |
| Chassis | 26 | `Health` |
| Chassis | 27 | `MaxHealth` |
| DummyObject | 44 | `ModelName` |
| DynamicQuest | 0 | `Belong` |
| DynamicQuest | 2 | `PrototypeId` |
| DynamicQuest | 57 | `targetName` |
| DynamicQuest | 58 | `hirerName` |
| DynamicQuest | 59 | `status` |
| DynamicQuest | 60 | `reward` |
| Gadget | 41 | `SlotNum` |
| Gun | 28 | `Damage` |
| Gun | 29 | `FiringRate` |
| Gun | 30 | `FiringRange` |
| Gun | 34 | `ChargeSize` |
| Gun | 35 | `ReChargingTime` |
| Gun | 36 | `ShellsInPool` |
| InfectionZone | 70 | `MinDistToPlayer` |
| InfectionZone | 71 | `CriticalTeamDist` |
| InfectionZone | 72 | `CriticalTeamTime` |
| InfectionZone | 73 | `InfectionTeamPrototypeName` |
| InfectionZone | 74 | `DropOutTimeOut` |
| Lair | 64 | `MaxDefenders` |
| Lair | 66 | `MaxAttackers` |
| Location | 49 | `Radius` |
| Location | 52 | `LookingTimeOut` |
| Location | 53 | `Active` |
| Location | 54 | `PassageAddress` |
| Location | 55 | `ExitLocation` |
| Location | 56 | `PassageActive` |
| Npc | 44 | `ModelName` |
| Npc | 45 | `skin` |
| Npc | 46 | `cfg` |
| Npc | 47 | `helloReplyNames` |
| Npc | 48 | `NpcType` |
| Obj | 0 | `Belong` |
| Obj | 1 | `Prototype` |
| Obj | 2 | `PrototypeId` |
| Obj | 3 | `Name` |
| PhysicObj | 4 | `Pos` |
| PhysicObj | 5 | `Rot` |
| PhysicObj | 45 | `Skin` |
| PhysicUnit | 77 | `PathsNames` |
| Player | 11 | `Money` |
| Player | 44 | `ModelName` |
| Player | 45 | `skin` |
| Player | 46 | `cfg` |
| SgNodeObj | 4 | `Pos` |
| SgNodeObj | 5 | `Rot` |
| SgNodeObj | 7 | `NodeScale` |
| SgNodeObj | 44 | `ModelFile` |
| SimplePhysicObj | 6 | `Mass` |
| SimplePhysicObj | 7 | `NodeScale` |
| StaticAutoGun | 26 | `Health` |
| Submarine | 75 | `PlacePosition` |
| Submarine | 76 | `PortPosition` |
| Team | 14 | `RemoveWhenChildrenDead` |
| Team | 15 | `TeamTacticPrototype` |
| Team | 16 | `TeamTacticShouldBeAssigned` |
| Town | 64 | `MaxDefenders` |
| Town | 65 | `OpenGateToPlayer` |
| Trigger | 0 | `Belong` |
| Trigger | 2 | `PrototypeId` |
| Vehicle | 12 | `DriftCoeff` |
| Vehicle | 13 | `GadgetAntiMissileRadius` |
| VehiclePart | 19 | `Durability` |
| VehiclePart | 20 | `MaxDurability` |
| VehiclePart | 21 | `Price` |
| Ware | 19 | `Durability` |

## Фабрика классов

`new` — собственный CreateObject; `null` — оригинал возвращает nil; `none` — наследуется CreateObject предка (создаваемый класс может отличаться от запрошенного); `other` — отдельная ветка оригинала. BoxyBody в оригинале делает assert: у нас Lua-ошибка.

| Класс | Регистрация оригинала |
|---|---|
| `AIManager` | new |
| `AdvancedButton` | none |
| `AdvancedList` | none |
| `AnimatedComplexPhysicObj` | null |
| `Application` | none |
| `ArtDlg` | new |
| `ArticulatedVehicle` | null |
| `AutoScrollTextWnd` | new |
| `Bar` | null |
| `BarDlg` | new |
| `Barricade` | null |
| `Basket` | null |
| `BasketButton` | new |
| `BasketCharacteristicsWnd` | new |
| `BasketList` | new |
| `BasketWnd` | new |
| `BindKeysWnd` | new |
| `BlastWave` | null |
| `BooksWnd` | new |
| `Boss02` | null |
| `Boss02Arm` | null |
| `Boss03` | null |
| `Boss03Part` | null |
| `Boss04` | null |
| `Boss04Drone` | null |
| `Boss04Part` | null |
| `Boss04Station` | null |
| `Boss04StationPart` | null |
| `BossArm` | null |
| `BossIndicatorWnd` | new |
| `BossMetalArm` | null |
| `BossMetalArmLoad` | null |
| `BoxyBody` | new |
| `BreakableObject` | null |
| `Building` | null |
| `BuildingButton` | new |
| `BuildingList` | new |
| `Bullet` | null |
| `BulletLauncher` | null |
| `ButtonWnd` | new |
| `BuyServiceSlider` | new |
| `CBButton` | new |
| `CBCharacteristicsWnd` | new |
| `CBList` | none |
| `CBWnd` | none |
| `CMiracle3d` | new |
| `Cabin` | null |
| `CabinButton` | new |
| `CabinCharacteristicsWnd` | new |
| `CabinList` | new |
| `CabinWnd` | new |
| `CaravanTeam` | null |
| `ChangeProfileWnd` | new |
| `CharacteristicsWnd` | none |
| `Chassis` | null |
| `CheckButton` | new |
| `CheckList` | new |
| `CheckWnd` | new |
| `Chest` | null |
| `ChildPanel` | new |
| `CinemaFadePanel` | new |
| `CinemaPanel` | new |
| `Cinematic` | new |
| `CinematicMover` | null |
| `ComboBoxWnd` | new |
| `ComplexModelWnd` | new |
| `ComplexPhysicObj` | null |
| `ComplexPhysicObjPartDescription` | new |
| `CompositeObj` | null |
| `CompoundGun` | null |
| `CompoundVehiclePart` | null |
| `ConsoleImp` | new |
| `ContextModelWnd` | new |
| `ControlOptionsWnd` | new |
| `ConversationWnd` | new |
| `CounterWnd` | new |
| `CreditsWnd` | new |
| `DamageInfoWnd` | new |
| `DecisionMatrix` | new |
| `DemoSplashWnd` | new |
| `DevideDlg` | new |
| `DragDropItemsWnd` | none |
| `DummyObject` | null |
| `DurabilityIndicatorInMainInterfaceWnd` | new |
| `DurabilityIndicatorWnd` | new |
| `DynamicQuest` | null |
| `DynamicQuestConvoy` | null |
| `DynamicQuestDestroy` | null |
| `DynamicQuestHunt` | null |
| `DynamicQuestPeace` | null |
| `DynamicQuestReach` | null |
| `DynamicScene` | new |
| `EditWnd` | new |
| `ElectronicDigitalWnd` | new |
| `EncyclopaediaWnd` | new |
| `EngineOilLocation` | null |
| `FadePanelBeforeNextMap` | new |
| `FadingMsgItem` | new |
| `FadingMsgList` | new |
| `FavoriteStringStatistic` | new |
| `FloatStatistic` | new |
| `Formation` | null |
| `FormattedStringsListBoxWnd` | new |
| `FuelIndicatorInMainInterfaceWnd` | new |
| `FuelIndicatorWnd` | new |
| `Gadget` | null |
| `GadgetWnd` | new |
| `GameImpulse` | none |
| `GameMenuWnd` | new |
| `GameOptionsWnd` | new |
| `GarageWnd` | new |
| `GenericBody` | new |
| `GeomObj` | null |
| `GeomObject` | new |
| `GeomObjectLandscape` | new |
| `GeomObjectPassCell` | new |
| `GeomObjectRoad` | new |
| `GeomObjectStatics` | new |
| `GeomObjectWater` | new |
| `GeomRepository` | new |
| `GlobalMapWnd` | new |
| `GlyphButton` | new |
| `GroundWnd` | new |
| `Gun` | null |
| `HealthIndicatorInMainInterfaceWnd` | new |
| `HealthIndicatorWnd` | new |
| `HelpInMainGameInterfaceWnd` | new |
| `HelpManager` | new |
| `HelpSimpleMsgWnd` | new |
| `HelpWnd` | new |
| `HistoryWnd` | new |
| `IConsole` | none |
| `IcoResourceInfo` | new |
| `IgrokaMochatWnd` | new |
| `ImageWnd` | new |
| `InfectionLair` | null |
| `InfectionTeam` | null |
| `InfectionZone` | null |
| `InfoWnd` | new |
| `IntIntRatioStatistic` | new |
| `IntStatistic` | new |
| `InventoryWnd` | new |
| `ItemInfoWnd` | new |
| `ItemModelWnd` | new |
| `ItemWnd` | none |
| `IzvratRepository` | new |
| `IzvratRepositoryWnd` | new |
| `JointedObj` | null |
| `JournalWnd` | new |
| `LSWnd` | new |
| `Lair` | null |
| `Landscape` | new |
| `Level` | new |
| `LevelConnectionsWnd` | new |
| `LevelIco` | new |
| `LevelInfoManager` | new |
| `LightObj` | null |
| `LineWnd` | new |
| `LoadWnd` | new |
| `LocalChartWnd` | new |
| `LocalMapWnd` | new |
| `Location` | null |
| `LocationPusher` | null |
| `MainCursorWnd` | new |
| `MainGameInterfaceWnd` | new |
| `MainMenuUI` | new |
| `MapComboBox` | new |
| `MapInfoPanel` | new |
| `MapMarkIcoWnd` | new |
| `MapMarkNameWnd` | new |
| `MapMarkWnd` | new |
| `MapSellItem` | new |
| `MapSellList` | new |
| `MenuWnd` | new |
| `Mine` | null |
| `MinePusher` | null |
| `ModalWnd` | new |
| `ModelArrayWnd` | new |
| `ModelWnd` | new |
| `Mortar` | null |
| `MortarShell` | null |
| `MortarVolleyLauncher` | null |
| `MotherPanel` | new |
| `MotherPanelTabButton` | new |
| `MsgBox` | new |
| `MsgBoxDlg` | new |
| `MsgManager` | new |
| `NPCMotionController` | null |
| `NailLocation` | null |
| `NavPointButton` | new |
| `NavPointMarkWnd` | new |
| `NewProfileWnd` | new |
| `Npc` | null |
| `NpcButton` | new |
| `NpcList` | new |
| `NpcModelWnd` | new |
| `Obj` | none |
| `ObjContainer` | new |
| `ObjPrefab` | null |
| `Object` | new |
| `OptionTabButton` | new |
| `OptionsWnd` | new |
| `ParticleSplinter` | null |
| `PhysicBody` | none |
| `PhysicObj` | null |
| `PhysicUnit` | null |
| `PlasmaBunch` | null |
| `PlasmaBunchLauncher` | null |
| `Player` | null |
| `PlayerMarkWnd` | new |
| `PlayerMoneyWnd` | new |
| `PlayerVehicleWnd` | new |
| `Profile` | new |
| `ProfileManager` | new |
| `ProgressBarWnd` | new |
| `QuestDizWnd` | new |
| `QuestItem` | new |
| `QuestItemList` | new |
| `QuestItemsWnd` | new |
| `QuestLabel` | new |
| `QuestStateManager` | new |
| `QuestStatusBtn` | new |
| `RadarWnd` | new |
| `RadioManager` | null |
| `RayBody` | new |
| `RechargeButton` | new |
| `RechargeList` | new |
| `RefuelButton` | new |
| `RefuelList` | new |
| `RepairButton` | new |
| `RepairList` | new |
| `RepliesManager` | new |
| `RepositoryItemWnd` | new |
| `RepositoryWnd` | new |
| `ReputationButton` | new |
| `ReputationList` | new |
| `ReputationWnd` | new |
| `RequestDifficultyWnd` | new |
| `ResourceInfo` | new |
| `RoadNode` | new |
| `Rocket` | null |
| `RocketLauncher` | null |
| `RocketVolleyLauncher` | null |
| `RopeObj` | null |
| `SaleWnd` | none |
| `SaveButton` | new |
| `SaveList` | new |
| `SaveSellButton` | new |
| `SaveSellList` | new |
| `SaveWnd` | new |
| `SavesManager` | new |
| `ScreenWnd` | new |
| `ScriptServer` | new |
| `ScrollWnd` | new |
| `Settlement` | null |
| `SgAnimatedModelNode` | new |
| `SgDecalsNode` | new |
| `SgGameUnitNode` | new |
| `SgLinesNode` | new |
| `SgLoadpointNode` | new |
| `SgNode` | new |
| `SgNodeArrayWnd` | new |
| `SgNodeObj` | null |
| `SgParticlesNode` | new |
| `SgParticlesOpaqueNode` | new |
| `SgPointLightSourceNode` | new |
| `SgProjectorNode` | new |
| `SgSoundSourceNode` | new |
| `SgSpriteNode` | new |
| `SgStaticModelNode` | new |
| `Shell` | null |
| `ShopWnd` | new |
| `SimplePhysicBody` | none |
| `SimplePhysicObj` | null |
| `SkinsWnd` | new |
| `SliderWnd` | new |
| `SmartCursorWnd` | new |
| `SmokeScreenLocation` | null |
| `SoundOptionsWnd` | new |
| `SpeedometerWnd` | new |
| `SphericBody` | new |
| `SplashWnd` | new |
| `Static2DPath` | new |
| `StaticAutoGun` | null |
| `Statistic` | none |
| `StatsButton` | new |
| `StatsList` | new |
| `StatsWnd` | new |
| `StringsListBoxWnd` | new |
| `SubjectButton` | new |
| `SubjectList` | new |
| `Submarine` | null |
| `TabWnd` | new |
| `TakSebeQuestLogWnd` | new |
| `TalkWithNpcDlg` | new |
| `TargetCapturedCursorWnd` | new |
| `TargetCapturingCursorWnd` | new |
| `TargetCursorWnd` | none |
| `TargetInfoCursorWnd` | new |
| `TargetInfoWnd` | new |
| `Team` | null |
| `TeamTactic` | null |
| `TeamTacticWithRoles` | null |
| `TemporaryLocation` | null |
| `TextBoxWnd` | new |
| `Thunderbolt` | null |
| `ThunderboltLauncher` | null |
| `TimeStatistic` | new |
| `Town` | null |
| `TownDlg` | new |
| `Trigger` | null |
| `TruxxImpulse` | new |
| `TurboAccelerationPusher` | null |
| `TwinklingLampWnd` | new |
| `VagabondTeam` | null |
| `Vehicle` | null |
| `VehicleCharacteristicsWnd` | new |
| `VehicleInfoPanel` | new |
| `VehiclePart` | null |
| `VehiclePartWnd` | new |
| `VehicleRecollection` | null |
| `VehicleRole` | null |
| `VehicleRoleBarrier` | null |
| `VehicleRoleCheater` | null |
| `VehicleRoleCoward` | null |
| `VehicleRoleMeat` | null |
| `VehicleRoleOppressor` | null |
| `VehicleRolePendulum` | null |
| `VehicleRoleSniper` | null |
| `VehicleSplinter` | null |
| `VehicleWnd` | new |
| `VideoOptionsWnd` | new |
| `VideoWnd` | new |
| `WanderersManager` | null |
| `Ware` | null |
| `WareItem` | new |
| `WareList` | new |
| `WareWnd` | new |
| `WeaponGroup` | new |
| `WeaponGroupButton` | new |
| `WeaponGroupButtonList` | new |
| `WeaponGroupChoiceDlg` | new |
| `WeaponGroupManager` | new |
| `WeaponInfoList` | new |
| `WeaponInfoWnd` | new |
| `WeaponSlotList` | new |
| `WeaponSlotWnd` | new |
| `Weather` | new |
| `WeatherClear` | new |
| `WeatherFoggy` | new |
| `WeatherInclement` | new |
| `WeatherThunderstorm` | new |
| `Wheel` | null |
| `WindowResourceInfo` | new |
| `Wnd` | new |
| `WndStation` | none |
| `Workshop` | null |
| `WorkshopVehicleWnd` | new |
| `ZnayuKakProdatWnd` | new |

## Границы поведенческой проверки

- AIParam: представление различает основные значения, но не все внутренние варианты ID/FLOAT/RANGE/STRING_LIST оригинала; AsRange — непрозрачный указатель. Требуется отдельное сравнение редких преобразований с оригинальным exe.
- Граф узлов: TTL, имена, origin, удаление и эффекты проверены; SpritesServer, именованные дети prefab и удаление корня со всеми моделями объектов не покрыты таким же сравнением.
- Фабрика: проверены независимые менеджеры, контейнеры, репозитории и наследование CreateObject. Полный игровой цикл физических объектов во втором созданном ObjContainer не проверен.
- Смена частей: проверены машины игрока и ИИ; отдельные механизмы боссов и стационарных башен не покрыты этим прогоном.

Эта ведомость отделяет завершённое покрытие зарегистрированных имён от перечисленных границ семантической совместимости.
