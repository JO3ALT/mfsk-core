unit ConsoleWindow;
{$mode objfpc}{$H+}
interface
uses Classes, SysUtils, Process, Forms, Controls, ExtCtrls, StdCtrls, Grids, Dialogs,
  Graphics, Buttons, ComCtrls, Types, WaterfallWindow, DxccHighlights, WorkedLog;

type
  EServerAbsent = class(Exception);

  TFt8Console = class(TForm)
    Bar, DeviceBar, BandBar, LeftPane, RightPane, PlanPane, ProgressPane: TPanel;
    ResetButton, CQButton, SetupButton: TButton;
    MonitorButton, ReadDialButton: TButton;
    BandBox, FrequencyBox: TComboBox;
    TxRfEdit: TEdit;
    StatusLabel, TxLabel, DialLabel, ConfirmedDialLabel, RxHeading, SequenceHeading: TLabel;
    WaterfallButton: TButton;
    TuneButton: TButton;
    InputSlider, PowerSlider: TTrackBar;
    InputLabel, PowerLabel: TLabel;
    OneQsoBox: TCheckBox;
    TxParityButton, ArmButton, HaltButton: TSpeedButton;
    ProgressHeading: TLabel;
    RxList: TListBox;
    SequenceGrid, ProgressGrid: TStringGrid;
    Split: TSplitter;
    PollTimer, LiveTimer: TTimer;
    procedure FormShown(Sender: TObject);
    procedure FormClosing(Sender: TObject; var CloseAction: TCloseAction);
    procedure SetupClick(Sender: TObject);
    procedure CQClick(Sender: TObject);
    procedure ResetClick(Sender: TObject);
    procedure StopClick(Sender: TObject);
    procedure MonitorClick(Sender: TObject);
    procedure ArmClick(Sender: TObject);
    procedure TxParityClick(Sender: TObject);
    procedure TxButtonPaint(Sender: TObject);
    procedure TuneClick(Sender: TObject);
    procedure InputChange(Sender: TObject);
    procedure PowerChange(Sender: TObject);
    procedure OneQsoClick(Sender: TObject);
    procedure ReadDialClick(Sender: TObject);
    procedure SelectClick(Sender: TObject);
    procedure DrawRxItem(Control: TWinControl; Index: Integer; ARect: TRect;
      State: TOwnerDrawState);
    procedure PrepareSequenceCell(Sender: TObject; ACol, ARow: Integer;
      AState: TGridDrawState);
    procedure DrawSequenceCell(Sender: TObject; ACol, ARow: Integer;
      ARect: TRect; AState: TGridDrawState);
    procedure ResizeMessageColumns(Sender: TObject);
    procedure LoadBand;
    procedure BandChange(Sender: TObject);
    procedure FrequencyChange(Sender: TObject);
    procedure DialWheel(Sender: TObject; Shift: TShiftState; WheelDelta: Integer;
      MousePos: TPoint; var Handled: Boolean);
    procedure PollStatus(Sender: TObject);
    procedure PollLive(Sender: TObject);
    procedure WaterfallClick(Sender: TObject);
    procedure WaterfallMouseDown(Sender: TObject; Button: TMouseButton;
      Shift: TShiftState; X, Y: Integer);
  private
    Host, Token, TxText: string;
    ServerExe, ServerConfig: string;
    OwnCall, PeerCall: string;
    { The line chosen in the received list, while that contact goes on. }
    ClickedText: string;
    Worked: TObject;
    WorkedBand: string;
    WorkedChecked: QWord;
    { Callsigns with their entity, and those still to be looked up. }
    KnownEntities, UnknownEntities: TStringList;
    { The line of this slot that the server took for the name sent to us. }
    NameText: string;
    StepTexts: TStringList;
    ServerId: string;
    SequenceCalls, AnsweringCq, RxHistory: Boolean;
    Monitoring, Armed, TxTest, Transmitting, DemoMonitor, DemoArmed: Boolean;
    Tuning, TuneRf, LevelsReady, UpdatingLevels: Boolean;
    TxParity: string;
    { Where the last transmission is shown, until it is known to have failed. }
    LastTxRow: Integer;
    PollActive, InitialDialPending: Boolean;
    { Band of the received list, as the entry of BandBox plus 1; 0 is unknown. }
    ShownBand: Integer;
    LastTxSlot, LastWaterfallSlot, DisplayedRxSlot, LastFinalRxSlot, DemoSent: string;
    RxSelections: TStringList;
    Dxcc: TDxccHighlights;
    PreviewRows: Integer;
    DemoSentSlot, DemoPolls: Integer;
    AutoSeqMode, DemoAutoSeq: Integer;
    Port: Word;
    DemoDial, DemoPlan: string;
    DemoSettings: TStringList;
    DemoStep, DemoRxStep, DemoSlot, DemoWatch: Integer;
    DemoHaveSlot: Boolean;
    SequenceSlot: string;
    SeenSequenceRows: TStringList;
    ConfirmedDial: QWord;
    Waterfall: TWaterfallForm;
    LivePcm, LiveSlotIds, WaterfallOpened: Boolean;
    LiveCursor: QWord;
    PendingPcm: TStringList;
    TxHz: Double;
    procedure UpdateTxRf;
    procedure CheckWorked(Sender: TObject; var Done: Boolean);
    function DecodeMark(const MessageText: string; out Shade: TWorkedMark): TDxccMark;
    procedure FindEntities(Sender: TObject; var Done: Boolean);
    procedure SaveState;
    procedure RestoreState;
    { Slot is the UTC slot number, or 0 if it is not known. }
    procedure AppendSequence(const Direction, SNR, Frequency, MessageText: string;
      Slot: Int64 = 0);
    procedure ClearSequence;
    procedure ClearReceived;
    procedure EnableTx;
    procedure ClearRows;
    procedure RemovePreview;
    procedure ShowProgress(const Mode, Stage, Acknowledgement, Repeats: string);
    procedure ShowDial(Hz: QWord);
    function DemoRequest(const Command: string): TStringList;
    function DemoCQText: string;
    procedure DemoSpectrum;
    function Request(const Command: RawByteString): TStringList;
    procedure ShowResponse(Lines: TStrings);
    procedure RunCommand(const Command: string);
    function LocalServer: Boolean;
    procedure EnsureServer;
    procedure RestartServer(const Command: string; ExpectedMode: Integer;
      const ExpectedCall: string = '');
  public
    constructor Create(AOwner: TComponent); override;
    destructor Destroy; override;
    procedure StartDemo;
  end;

var
  Console: TFt8Console;
  DemoMode: Boolean = False;

implementation
uses LazFileUtils, DateUtils, LocalPorts, IniFiles, Sockets, Math, SetupDialog, LCLType
  {$IFDEF UNIX}, BaseUnix{$ELSE}, WinSock2{$ENDIF};

const
  { Where the entity starts in a received row, after the longest usual message. }
  EntityLeft = 335;
  ClickMark = 1;
  NameMark = 2;
  FailMark = 3;

type
  TBandPreset = record
    Band: Integer;
    Hz: QWord;
    LabelText: string;
  end;

{$R *.lfm}

const
  SlotBytes = 240000;
  BandNames: array[0..10] of string = ('160 m', '80 m', '60 m (outside JA)',
    '40 m', '30 m', '20 m', '17 m', '15 m', '12 m', '10 m', '6 m');
  BandPresets: array[0..15] of TBandPreset = (
    (Band:0; Hz:1840000; LabelText:'1.840 MHz'),
    (Band:0; Hz:1908000; LabelText:'1.908 MHz (JA)'),
    (Band:0; Hz:1810000; LabelText:'1.810 MHz (Region 1)'),
    (Band:1; Hz:3573000; LabelText:'3.573 MHz'),
    (Band:1; Hz:3531000; LabelText:'3.531 MHz (JA)'),
    (Band:2; Hz:5357000; LabelText:'5.357 MHz (outside JA)'),
    (Band:3; Hz:7074000; LabelText:'7.074 MHz'),
    (Band:3; Hz:7041000; LabelText:'7.041 MHz (JA)'),
    (Band:4; Hz:10136000; LabelText:'10.136 MHz'),
    (Band:5; Hz:14074000; LabelText:'14.074 MHz'),
    (Band:6; Hz:18100000; LabelText:'18.100 MHz'),
    (Band:7; Hz:21074000; LabelText:'21.074 MHz'),
    (Band:8; Hz:24915000; LabelText:'24.915 MHz'),
    (Band:9; Hz:28074000; LabelText:'28.074 MHz'),
    (Band:10; Hz:50313000; LabelText:'50.313 MHz'),
    (Band:10; Hz:50323000; LabelText:'50.323 MHz (DX)'));

constructor TFt8Console.Create(AOwner: TComponent);
var Ini: TIniFile; I: Integer; ExeDir, WorkedPath: string;
begin
  inherited Create(AOwner);
  AutoSeqMode := -1;
  if not DemoMode then
  begin
    Ini := TIniFile.Create(ChangeFileExt(ParamStr(0), '.ini'));
    try
      Host := Ini.ReadString('server', 'host', '127.0.0.1');
      Port := Ini.ReadInteger('server', 'port', 4738);
      Token := Ini.ReadString('server', 'token', '');
      ServerExe := Ini.ReadString('server', 'exe', '');
      ServerConfig := Ini.ReadString('server', 'config', '');
    finally
      Ini.Free;
    end;
  end;
  StatusLabel.Caption := 'Server: ' + Host + ':' + IntToStr(Port);

  for I := Low(BandNames) to High(BandNames) do BandBox.Items.Add(BandNames[I]);
  BandBox.ItemIndex := 5;
  LoadBand;

  Waterfall := TWaterfallForm.CreateNew(Self);
  Waterfall.OnMouseDown := @WaterfallMouseDown;
  Waterfall.PopupParent := Self;
  PendingPcm := TStringList.Create;
  KnownEntities := TStringList.Create;
  KnownEntities.Sorted := True;
  KnownEntities.CaseSensitive := True;
  UnknownEntities := TStringList.Create;
  UnknownEntities.Sorted := True;
  UnknownEntities.Duplicates := dupIgnore;
  Application.AddOnIdleHandler(@FindEntities, False);
  if not DemoMode and (ServerConfig <> '') then
  begin
    Worked := TWorkedLog.Create(ExpandFileName(CreateAbsolutePath(ServerConfig,
      ExtractFilePath(ParamStr(0)))));
    Application.AddOnIdleHandler(@CheckWorked, False);
  end;
  StepTexts := TStringList.Create;
  TxHz := 1500;
  Waterfall.SetMarker(TxHz);

  RxSelections := TStringList.Create;
  ExeDir := ExtractFilePath(ParamStr(0));
  WorkedPath := ExeDir + 'lotw_entities.csv';
  if not FileExists(WorkedPath) then
    WorkedPath := ExpandFileName(ExeDir + '../lotw_entities.csv');
  Dxcc := TDxccHighlights.Create(ExeDir + 'dxcc_entities.tsv', WorkedPath);
  if Worked <> nil then
    Dxcc.LoadContacts(ExtractFilePath(WorkedPath) + 'band_contacts.csv');
  SequenceGrid.Cells[0, 0] := 'Time';
  SequenceGrid.Cells[1, 0] := 'I/O';
  SequenceGrid.Cells[2, 0] := 'dB';
  SequenceGrid.Cells[3, 0] := 'Hz';
  SequenceGrid.Cells[4, 0] := 'Message';
  SequenceGrid.ColWidths[0] := 65;
  SequenceGrid.ColWidths[1] := 32;
  SequenceGrid.ColWidths[2] := 40;
  SequenceGrid.ColWidths[3] := 65;

  SequenceGrid.Options := SequenceGrid.Options + [goRowSelect];
  ProgressGrid.Cells[0, 0] := 'Step';
  ProgressGrid.Cells[1, 0] := 'Exchange';
  ProgressGrid.ColWidths[0] := 54;
  ResizeMessageColumns(nil);
  ProgressGrid.Options := ProgressGrid.Options - [goEditing] + [goRowSelect];
  SeenSequenceRows := TStringList.Create;
end;

procedure CloseConnection(Socket: TSocket);
begin
  {$IFDEF UNIX} fpClose(Socket); {$ELSE} CloseSocket(Socket); {$ENDIF}
end;

function TFt8Console.Request(const Command: RawByteString): TStringList;
var Socket: TSocket; Addr: TInetSockAddr; Bytes, Reply: RawByteString;
  Buffer: array[0..8191] of AnsiChar; Count, Sent: Integer;
  {$IFDEF UNIX} Timeout: TTimeVal; {$ELSE} Timeout: LongInt; {$ENDIF}
begin
  if DemoMode then Exit(DemoRequest(Command));
  if Token = '' then
    raise Exception.Create('Set the server token in ft8console.ini');
  FillChar(Addr, SizeOf(Addr), 0);
  Addr.sin_family := AF_INET;
  Addr.sin_port := htons(Port);
  Addr.sin_addr := StrToNetAddr(Host);
  if Addr.sin_addr.s_addr = 0 then
    raise Exception.Create('Use an IPv4 address in ft8console.ini');
  Socket := fpSocket(AF_INET, SOCK_STREAM, 0);
  if Socket = TSocket(-1) then
    raise Exception.Create('Could not create TCP socket');
  try
    {$IFDEF UNIX}
    Timeout.tv_usec := 0;
    if Copy(Command, 1, 4) = 'LIVE' then Timeout.tv_sec := 1
    else if Command = 'SHUTDOWN' then Timeout.tv_sec := 10 else Timeout.tv_sec := 90;
    {$ELSE}
    if Copy(Command, 1, 4) = 'LIVE' then Timeout := 1000
    else if Command = 'SHUTDOWN' then Timeout := 10000 else Timeout := 90000;
    {$ENDIF}
    fpSetSockOpt(Socket, SOL_SOCKET, SO_RCVTIMEO, @Timeout, SizeOf(Timeout));
    fpSetSockOpt(Socket, SOL_SOCKET, SO_SNDTIMEO, @Timeout, SizeOf(Timeout));
    if fpConnect(Socket, @Addr, SizeOf(Addr)) <> 0 then
      raise EServerAbsent.Create('Could not connect to the FT8 server');
    Bytes := Token + ' ' + Command + #10;
    Sent := 0;
    while Sent < Length(Bytes) do
    begin
      Count := fpSend(Socket, @Bytes[Sent + 1], Length(Bytes) - Sent, 0);
      if Count <= 0 then raise Exception.Create('TCP send failed');
      Inc(Sent, Count);
    end;
    Reply := '';
    repeat
      Count := fpRecv(Socket, @Buffer[0], SizeOf(Buffer), 0);
      if Count < 0 then raise Exception.Create('TCP receive failed or timed out');
      if Count > 0 then
      begin
        SetString(Bytes, PAnsiChar(@Buffer[0]), Count);
        Reply := Reply + Bytes;
        if Length(Reply) > SlotBytes * 2 + 65536 then
          raise Exception.Create('Server response too large');
      end;
    until Count = 0;
  finally
    CloseConnection(Socket);
  end;
  Result := TStringList.Create;
  try
    Result.Text := Reply;
    if (Result.Count < 2) or (Result[Result.Count - 1] <> '.') then
      raise Exception.Create('Incomplete server response');
    if Copy(Result[0], 1, 3) <> 'OK ' then
      raise Exception.Create(Result[0]);
    for Count := 1 to Result.Count - 2 do
      if Copy(Result[Count], 1, 4) = 'ERR ' then
        raise Exception.Create(Result[Count]);
  except
    Result.Free;
    raise;
  end;
end;

procedure TFt8Console.ShowResponse(Lines: TStrings);
var Fields: TStringList; I, Offset, VisibleRows: Integer; Target, WatchHz, Frequency: Double;
  SelectionKey: string;
  SlotId, Activity, AutoError, Mode, Stage, Ack, Repeats: string;
  AppendRx, EarlyRx, TxStarts: Boolean;
  RxUtcSlot: string;
  NumberFormat: TFormatSettings;
begin
  if Lines[0] = 'OK RIG_FREQ' then
  begin
    PendingPcm.Clear;
    for I := 1 to Lines.Count - 2 do
      if Copy(Lines[I], 1, 5) = 'FREQ' + #9 then
      begin
        ShowDial(StrToQWordDef(Copy(Lines[I], 6, MaxInt), 0));
      end;
    if DemoMode then StatusLabel.Caption := 'DEMO | simulated rig'
    else StatusLabel.Caption := 'Hamlib: dial frequency read back';
    Exit;
  end;
  NumberFormat := DefaultFormatSettings;
  NumberFormat.DecimalSeparator := '.';
  Fields := TStringList.Create;
  try
    Fields.StrictDelimiter := True;
    Fields.Delimiter := #9;
    Fields.QuoteChar := #0;
    TxText := '';
    WatchHz := -1;
    NameText := '';
    TxStarts := False;
    RxUtcSlot := '';
    SlotId := '';
    Activity := '';
    AutoError := '';
    Mode := '';
    TxLabel.Caption := 'TX: —';
    for I := 1 to Lines.Count - 2 do
    begin
      if Copy(Lines[I], 1, 6) = 'TX_HZ' + #9 then
        TxHz := StrToFloatDef(Copy(Lines[I], 7, MaxInt), TxHz, NumberFormat)
      else if Copy(Lines[I], 1, 8) = 'AUTOSEQ' + #9 then
        AutoSeqMode := StrToIntDef(Copy(Lines[I], 9, MaxInt), -1)
      else if Copy(Lines[I], 1, 10) = 'PEER_NAME' + #9 then
        NameText := Copy(Lines[I], 11, MaxInt)
      else if Copy(Lines[I], 1, 9) = 'WATCH_HZ' + #9 then
        WatchHz := StrToFloatDef(Copy(Lines[I], 10, MaxInt), -1, NumberFormat)
      else if Copy(Lines[I], 1, 12) = 'RX_UTC_SLOT' + #9 then
        RxUtcSlot := Copy(Lines[I], 13, MaxInt)
      else if Copy(Lines[I], 1, 8) = 'RX_SLOT' + #9 then
        SlotId := Copy(Lines[I], 9, MaxInt)
      else if Copy(Lines[I], 1, 5) = 'DIAL' + #9 then
      begin
        if StrToQWordDef(Copy(Lines[I], 6, MaxInt), 0) > 0 then
          ShowDial(StrToQWordDef(Copy(Lines[I], 6, MaxInt), 0));
      end
      else if Lines[I] = 'LIVE_PCM' + #9 + '1' then LivePcm := True
      else if Lines[I] = 'LIVE_SLOT_IDS' + #9 + '1' then LiveSlotIds := True
      else if Lines[I] = 'TX_TEST' + #9 + '1' then TxTest := True
      else if Lines[I] = 'TX_TEST' + #9 + '0' then TxTest := False
      else if Lines[I] = 'TUNE_RF' + #9 + '1' then TuneRf := True
      else if Lines[I] = 'TUNE_RF' + #9 + '0' then TuneRf := False
      else if Copy(Lines[I], 1, 7) = 'LEVELS' + #9 then
      begin
        Fields.DelimitedText := Lines[I];
        if Fields.Count = 3 then
        begin
          UpdatingLevels := True;
          try
            InputSlider.Position := StrToIntDef(Fields[1], 50);
            PowerSlider.Position := StrToIntDef(Fields[2], 10);
            InputLabel.Caption := 'Input ' + IntToStr(InputSlider.Position) + '%';
            PowerLabel.Caption := 'Output ' + IntToStr(PowerSlider.Position) + '%';
            { Too little audio for any useful RF: easy to miss, so mark it. }
            if PowerSlider.Position < 10 then PowerLabel.Font.Color := clRed
            else PowerLabel.Font.Color := clDefault;
            LevelsReady := True;
          finally
            UpdatingLevels := False;
          end;
        end;
      end
      else if Lines[I] = 'RX_HISTORY' + #9 + '1' then RxHistory := True
      else if Copy(Lines[I], 1, 12) = 'SINGLE_SHOT' + #9 then
      begin
        UpdatingLevels := True;
        try
          OneQsoBox.Checked := Copy(Lines[I], 13, 1) = '1';
          OneQsoBox.Enabled := True;
        finally
          UpdatingLevels := False;
        end;
      end
      else if Copy(Lines[I], 1, 10) = 'SERVER_ID' + #9 then
      begin
        if (ServerId <> '') and (ServerId <> Copy(Lines[I], 11, MaxInt)) then ClearReceived;
        ServerId := Copy(Lines[I], 11, MaxInt);
      end
      else if Copy(Lines[I], 1, 10) = 'TX_PARITY' + #9 then
      begin
        TxParity := Copy(Lines[I], 11, MaxInt);
        TxParityButton.Down := TxParity = 'odd';
      end
      else if Copy(Lines[I], 1, 13) = 'SEQ_PROGRESS' + #9 then
      begin
        StepTexts.Clear;
        Fields.DelimitedText := Lines[I];
        if Fields.Count = 5 then
        begin
          Mode := Fields[1];
          Stage := Fields[2];
          Ack := Fields[3];
          Repeats := Fields[4];
        end;
      end
      else if Copy(Lines[I], 1, 9) = 'SEQ_STEP' + #9 then
      begin
        Fields.DelimitedText := Lines[I];
        if Fields.Count = 3 then StepTexts.Values[Fields[1]] := Fields[2];
      end
      else if Copy(Lines[I], 1, 10) = 'SEQ_CALLS' + #9 then
      begin
        Fields.DelimitedText := Lines[I];
        if Fields.Count = 4 then
        begin
          SequenceCalls := True;
          OwnCall := Fields[1];
          PeerCall := Fields[2];
          if PeerCall = '-' then PeerCall := '';
          if PeerCall = '' then ClickedText := '';
          AnsweringCq := Fields[3] = '1';
        end;
      end
      else if Copy(Lines[I], 1, 10) = 'WATERFALL' + #9 then
      begin
        if not LivePcm and not Transmitting then
        begin
          Offset := 11;
          while Offset + 3199 <= Length(Lines[I]) do
          begin
            Waterfall.AddPcmHex(Copy(Lines[I], Offset, 3200), StrToQWordDef(SlotId, 0));
            Inc(Offset, 3200);
          end;
        end;
        LastWaterfallSlot := SlotId;
      end
      else if Copy(Lines[I], 1, 9) = 'AUTO_RUN' + #9 then
      begin
        Fields.DelimitedText := Lines[I];
        if Fields.Count <> 4 then Continue;
        Monitoring := Fields[1] = '1';
        Armed := Fields[2] = '1';
        Activity := Fields[3];
        Tuning := (Activity = 'TUNE') or (Activity = 'TUNE TEST');
        Transmitting := Tuning or (Activity = 'TX') or (Activity = 'TX TEST');
        TuneButton.Enabled := TxTest or TuneRf;
        if Tuning then TuneButton.Caption := 'Stop tune'
        else if TuneRf then TuneButton.Caption := 'Tune'
        else TuneButton.Caption := 'Tune test';
        if Monitoring then MonitorButton.Caption := 'Stop monitor'
        else MonitorButton.Caption := 'Monitor';
        if TxTest then
        begin
          if Armed then ArmButton.Caption := 'Disable TX test'
          else ArmButton.Caption := 'Enable TX test';
          HaltButton.Caption := 'Halt TX test';
        end
        else
        begin
          if Armed then ArmButton.Caption := 'Disable TX'
          else ArmButton.Caption := 'Enable TX';
          HaltButton.Caption := 'Halt TX';
        end;
        ArmButton.Invalidate;
        HaltButton.Invalidate;
        PollTimer.Enabled := Monitoring or Armed or (Activity <> 'IDLE');
      end
      else if Copy(Lines[I], 1, 11) = 'AUTO_ERROR' + #9 then
        AutoError := Copy(Lines[I], 12, MaxInt)
      else if Copy(Lines[I], 1, 9) = 'TX_START' + #9 then
      begin
        TxStarts := True;
        Fields.DelimitedText := Lines[I];
        if (Fields.Count = 4) and (Fields[1] <> LastTxSlot) then
        begin
          if TxTest then AppendSequence('TEST', '', Fields[2], Fields[3], StrToInt64Def(Fields[1], 0))
          else AppendSequence('TX', '', Fields[2], Fields[3], StrToInt64Def(Fields[1], 0));
          LastTxSlot := Fields[1];
          LastTxRow := SequenceGrid.RowCount - 1;
        end;
      end
      else if Copy(Lines[I], 1, 10) = 'TX_FAILED' + #9 then
      begin
        if (Copy(Lines[I], 11, MaxInt) = LastTxSlot) and (LastTxRow > 0)
          and (LastTxRow < SequenceGrid.RowCount) then
        begin
          SequenceGrid.Objects[0, LastTxRow] := TObject(PtrUInt(FailMark));
          SequenceGrid.Cells[4, LastTxRow] := SequenceGrid.Cells[4, LastTxRow] + '  (halted)';
          LastTxRow := 0;
          SequenceGrid.Invalidate;
        end;
      end
      else if Copy(Lines[I], 1, 8) = 'TX_DONE' + #9 then
      begin
        Fields.DelimitedText := Lines[I];
        { Only for a server that does not report the start: this may be the one before. }
        if (Fields.Count = 4) and (Fields[1] <> LastTxSlot) and not TxStarts then
        begin
          if TxTest then AppendSequence('TEST', '', Fields[2], Fields[3], StrToInt64Def(Fields[1], 0))
          else AppendSequence('TX', '', Fields[2], Fields[3], StrToInt64Def(Fields[1], 0));
          LastTxSlot := Fields[1];
        end;
      end
      else if Copy(Lines[I], 1, 3) = 'TX' + #9 then
      begin
        Fields.DelimitedText := Lines[I];
        if Fields.Count <> 3 then Continue;
        TxText := Fields[2];
        TxLabel.Caption := 'TX: ' + TxText + '   [' + Fields[1] + ' Hz]';
      end;
    end;
    if WatchHz > 0 then Target := WatchHz else Target := TxHz;
    Waterfall.SetMarker(TxHz);
    if Mode <> '' then
    begin
      ShowProgress(Mode, Stage, Ack, Repeats);
      if AutoSeqMode >= 0 then
        ProgressHeading.Caption := ProgressHeading.Caption + ' | AutoSeq ' + IntToStr(AutoSeqMode);
      if Activity = 'TX TEST' then ProgressHeading.Caption := ProgressHeading.Caption + ' | TX test running';
    end;
    LiveTimer.Enabled := LivePcm and Monitoring and not Transmitting;
    if not LiveTimer.Enabled then PendingPcm.Clear;
    UpdateTxRf;
    EarlyRx := Pos('early:', SlotId) = 1;
    if Lines[0] = 'OK RESET' then
    begin
      ClearReceived;
      ClearSequence;
    end;
    if Lines[0] = 'OK WAIT' then RemovePreview;
    if (Lines[0] = 'OK SLOT') and (SlotId <> '') then
    begin
      VisibleRows := Max(1, RxList.ClientHeight div Max(1, RxList.ItemHeight));
      AppendRx := (SlotId <> DisplayedRxSlot) and (EarlyRx or (SlotId <> LastFinalRxSlot));
      if SlotId <> DisplayedRxSlot then
      begin
        RemovePreview;
        DisplayedRxSlot := SlotId;
      end;
      if not EarlyRx then LastFinalRxSlot := SlotId;
      { The early and the final rows of a slot are shown once each. }
      if EarlyRx then RxUtcSlot := Copy(SlotId, 7, MaxInt);
      if RxUtcSlot = '' then RxUtcSlot := SlotId;
      if RxUtcSlot <> SequenceSlot then
      begin
        SeenSequenceRows.Clear;
        SequenceSlot := RxUtcSlot;
      end;
      for I := 1 to Lines.Count - 2 do
        if Copy(Lines[I], 1, 3) = 'RX' + #9 then
        begin
          Fields.DelimitedText := Lines[I];
          if Fields.Count <> 5 then Continue;
          if AppendRx then
          begin
            SelectionKey := SlotId + ' ' + Fields[1];
            if EarlyRx then Inc(PreviewRows);
            RxSelections.Add(SelectionKey);
            { The object is 1 for the slots that start at 15 and 45 seconds. }
            RxList.Items.AddObject(Format('%5s dB  %7s Hz  %s', [Fields[2], Fields[3], Fields[4]]),
              TObject(PtrInt(StrToInt64Def(RxUtcSlot, 0) and 1)));
          end;
          Frequency := StrToFloatDef(Fields[3], -1000, NumberFormat);
          if (Target > 0) and (Abs(Frequency - Target) <= 50)
              and (SeenSequenceRows.IndexOf(Fields[4]) < 0) then
          begin
            AppendSequence('RX', Fields[2], Fields[3], Fields[4], StrToInt64Def(RxUtcSlot, 0));
            SeenSequenceRows.Add(Fields[4]);
          end;
        end;
      if AppendRx then
      begin
        while RxList.Items.Count > 900 do
        begin
          RxList.Items.Delete(0);
          RxSelections.Delete(0);
        end;
        RxList.TopIndex := Max(0, RxList.Items.Count - VisibleRows);
      end;
    end;
    StatusLabel.Caption := Lines[0];
    if Activity <> '' then StatusLabel.Caption := 'Slot: ' + Activity;
    if EarlyRx then StatusLabel.Caption := 'RX preview';
    if AutoError <> '' then StatusLabel.Caption := AutoError;
    if DemoMode then StatusLabel.Caption := 'DEMO | ' + StatusLabel.Caption;
  finally
    Fields.Free;
  end;
end;

procedure TFt8Console.ShowProgress(const Mode, Stage, Acknowledgement, Repeats: string);
var
  Current: Integer;
  StateText: string;

  { The text the server would send, or the description when it has none. }
  procedure Step(Row: Integer; const Code, Description: string);
  var Text: string;
  begin
    Text := StepTexts.Values[Code];
    if Text = '' then Text := Description;
    ProgressGrid.Cells[0, Row] := IntToStr(Row);
    if Code = Stage then
    begin
      Current := Row;
      ProgressGrid.Cells[0, Row] := '> ' + IntToStr(Row);
      if (StepTexts.Values[Code] = '') and (TxText <> '') then Text := TxText;
    end;
    ProgressGrid.Cells[1, Row] := Text;
  end;

begin
  Current := 0;
  ProgressGrid.RowCount := 8;
  Step(1, 'CQ', 'CQ / wait for a caller');
  if AnsweringCq and (PeerCall <> '') then
    ProgressGrid.Cells[1, 1] := 'CQ from ' + PeerCall;
  Step(2, 'GRID', 'Grid reply (when answering a CQ with a grid)');
  Step(3, 'REPORT', 'Signal report (+/- dB)');
  Step(4, 'ROGER', 'Roger report (R+/- dB)');
  Step(5, 'ACK', 'Acknowledge (' + Acknowledgement + ')');
  if Mode = 'NP' then Step(6, 'NAME', 'Exchange OP name and 73')
  else Step(6, 'FINAL', 'Closing 73');
  Step(7, 'DONE', 'Complete');
  ProgressGrid.Row := Max(1, Current);
  if Current = 0 then StateText := 'Idle'
  else if Stage = 'DONE' then StateText := 'Complete'
  else StateText := 'Step ' + IntToStr(Current) + ' | attempts ' + Repeats;
  ProgressHeading.Caption := Mode + ' sequence | ' + StateText;
end;

procedure TFt8Console.ClearSequence;
var Column: Integer;
begin
  SequenceGrid.RowCount := 2;
  for Column := 0 to 4 do SequenceGrid.Cells[Column, 1] := '';
  SequenceGrid.Objects[0, 1] := nil;
  SequenceGrid.Objects[1, 1] := nil;
  SequenceSlot := '';
  LastWaterfallSlot := '';
  LastTxSlot := '';
  LastTxRow := 0;
  SeenSequenceRows.Clear;
end;

procedure TFt8Console.AppendSequence(const Direction, SNR, Frequency, MessageText: string;
  Slot: Int64);
const MaxRows = 2048; FirstRealSlot = 100000000;
var Row: Integer;
begin
  if (SequenceGrid.RowCount = 2) and (SequenceGrid.Cells[0, 1] = '') then Row := 1
  else
  begin
    if SequenceGrid.RowCount >= MaxRows + 1 then
    begin
      SequenceGrid.DeleteRow(1);
      Dec(LastTxRow);
    end;
    { What the final decode adds belongs before our transmission that has
      started since. }
    Row := SequenceGrid.RowCount;
    if Slot > 0 then
      while (Row > 1) and (Int64(PtrInt(SequenceGrid.Objects[1, Row - 1])) > Slot) do Dec(Row);
    SequenceGrid.InsertColRow(False, Row);
    if LastTxRow >= Row then Inc(LastTxRow);
  end;
  SequenceGrid.Objects[1, Row] := TObject(PtrInt(Slot));
  if Slot < FirstRealSlot then SequenceGrid.Cells[0, Row] := FormatDateTime('hh:nn:ss', Now)
  else SequenceGrid.Cells[0, Row] := FormatDateTime('hh:nn:ss', UnixToDateTime(Slot * 15, False));
  SequenceGrid.Cells[1, Row] := Direction;
  SequenceGrid.Cells[2, Row] := SNR;
  SequenceGrid.Cells[3, Row] := Frequency;
  SequenceGrid.Cells[4, Row] := MessageText;
  { The colour stays with the row; the objects are only marks. }
  SequenceGrid.Objects[0, Row] := nil;
  if (Direction = 'RX') and (MessageText <> '') then
    if MessageText = NameText then SequenceGrid.Objects[0, Row] := TObject(PtrUInt(NameMark))
    else if MessageText = ClickedText then SequenceGrid.Objects[0, Row] := TObject(PtrUInt(ClickMark));
  { Cells whose text stays the same, such as an empty dB, keep their old colour. }
  SequenceGrid.Invalidate;
  SequenceGrid.Row := SequenceGrid.RowCount - 1;
  SequenceGrid.TopRow := Max(1, SequenceGrid.RowCount - SequenceGrid.VisibleRowCount);
end;

procedure TFt8Console.UpdateTxRf;
begin
  if ConfirmedDial = 0 then TxRfEdit.Text := '—'
  else TxRfEdit.Text := UIntToStr(ConfirmedDial + QWord(Round(TxHz)));
end;

procedure TFt8Console.RunCommand(const Command: string);
var Lines: TStringList;
begin
  try
    Lines := Request(Command);
    try
      if Copy(Command, 1, 5) = 'PLAY ' then
        AppendSequence('TX', '', IntToStr(Round(TxHz)), Copy(Command, 6, MaxInt));
      ShowResponse(Lines);
    finally
      Lines.Free;
    end;
  except
    on E: Exception do StatusLabel.Caption := E.Message;
  end;
end;

procedure TFt8Console.MonitorClick(Sender: TObject);
begin
  if Monitoring then RunCommand('MONITOR 0') else RunCommand('MONITOR 1');
end;

procedure TFt8Console.ArmClick(Sender: TObject);
begin
  if Armed then RunCommand('ARM_TX 0') else EnableTx;
end;

procedure TFt8Console.EnableTx;
begin
  if TxParity = 'any' then RunCommand('SET_TX_PARITY even');
  RunCommand('ARM_TX 1');
end;

{ Native buttons ignore Color, so the active transmit controls are painted here. }
procedure TFt8Console.TxButtonPaint(Sender: TObject);
var
  Button: TSpeedButton;
  Area: TRect;
  Style: TTextStyle;
  NormalText: TColor;
begin
  Button := Sender as TSpeedButton;
  { Yellow while sending is enabled, red while it is on the air. }
  if (Button = ArmButton) and not Armed then Exit;
  if (Button = HaltButton) and not Transmitting then Exit;
  Area := Rect(1, 1, Button.Width - 1, Button.Height - 1);
  with Button.Canvas do
  begin
    { The button reuses this canvas font for its normal caption. }
    NormalText := Font.Color;
    Brush.Style := bsSolid;
    if Button = HaltButton then
    begin
      Brush.Color := RGBToColor(208, 0, 0);
      Font.Color := clWhite;
    end
    else
    begin
      Brush.Color := RGBToColor(255, 221, 0);
      Font.Color := clBlack;
    end;
    Pen.Color := clGray;
    Rectangle(Area);
    Style := TextStyle;
    Style.Alignment := taCenter;
    Style.Layout := tlCenter;
    Style.Opaque := False;
    TextRect(Area, Area.Left, Area.Top, Button.Caption, Style);
    Font.Color := NormalText;
  end;
end;

procedure TFt8Console.TxParityClick(Sender: TObject);
begin
  if DemoMode then Exit;
  if TxParityButton.Down then RunCommand('SET_TX_PARITY odd')
  else RunCommand('SET_TX_PARITY even');
  SaveState;
end;

procedure TFt8Console.TuneClick(Sender: TObject);
begin
  if Tuning then RunCommand('TUNE 0') else RunCommand('TUNE 1');
end;

procedure TFt8Console.InputChange(Sender: TObject);
begin
  if LevelsReady and not UpdatingLevels then
    RunCommand('SET_INPUT_LEVEL ' + IntToStr(InputSlider.Position));
end;

procedure TFt8Console.OneQsoClick(Sender: TObject);
begin
  if UpdatingLevels then Exit;
  if OneQsoBox.Checked then RunCommand('SET_SINGLE_SHOT 1')
  else RunCommand('SET_SINGLE_SHOT 0');
end;

procedure TFt8Console.PowerChange(Sender: TObject);
begin
  if LevelsReady and not UpdatingLevels then
    RunCommand('SET_OUTPUT_LEVEL ' + IntToStr(PowerSlider.Position));
end;

procedure TFt8Console.PollStatus(Sender: TObject);
begin
  if PollActive then Exit;
  PollActive := True;
  try
    if LivePcm then RunCommand('STATUS')
    else if LastWaterfallSlot = '' then RunCommand('STATUS 0')
    else RunCommand('STATUS ' + LastWaterfallSlot);
    if InitialDialPending and not Transmitting then
    begin
      InitialDialPending := False;
      RunCommand('RIG_FREQ');
    end;
  finally
    PollActive := False;
  end;
end;

procedure TFt8Console.LoadBand;
var I: Integer;
begin
  { Each entry carries its frequency in Hz. }
  FrequencyBox.Items.Clear;
  for I := Low(BandPresets) to High(BandPresets) do
    if BandPresets[I].Band = BandBox.ItemIndex then
      FrequencyBox.Items.AddObject(BandPresets[I].LabelText, TObject(PtrInt(BandPresets[I].Hz)));
  if FrequencyBox.Items.Count > 0 then FrequencyBox.ItemIndex := 0;
end;

{ Show what the radio reports: the nearest band and, if the frequency is not one
  of its presets, the actual frequency as an extra entry. }
procedure TFt8Console.ShowDial(Hz: QWord);
var I, Nearest: Integer; NumberFormat: TFormatSettings;
begin
  ConfirmedDial := Hz;
  if Hz = 0 then ConfirmedDialLabel.Caption := '  RX dial: —'
  else
  begin
    ConfirmedDialLabel.Caption := '  RX dial: ' + UIntToStr(Hz) + ' Hz';
    Nearest := Low(BandPresets);
    for I := Low(BandPresets) to High(BandPresets) do
      if Abs(Int64(BandPresets[I].Hz) - Int64(Hz))
          < Abs(Int64(BandPresets[Nearest].Hz) - Int64(Hz)) then Nearest := I;
    BandBox.ItemIndex := BandPresets[Nearest].Band;
    { Stations of another band cannot be called on this one. }
    if (ShownBand <> 0) and (ShownBand <> BandBox.ItemIndex + 1) then ClearRows;
    ShownBand := BandBox.ItemIndex + 1;
    LoadBand;
    I := FrequencyBox.Items.IndexOfObject(TObject(PtrInt(Hz)));
    if I < 0 then
    begin
      NumberFormat := DefaultFormatSettings;
      NumberFormat.DecimalSeparator := '.';
      I := 0;
      FrequencyBox.Items.InsertObject(0,
        FormatFloat('0.000000', Hz / 1000000, NumberFormat) + ' MHz', TObject(PtrInt(Hz)));
    end;
    FrequencyBox.ItemIndex := I;
  end;
  UpdateTxRf;
end;

procedure TFt8Console.BandChange(Sender: TObject);
begin
  LoadBand;
  FrequencyChange(Sender);
end;

procedure TFt8Console.FrequencyChange(Sender: TObject);
var Hz: QWord; OldBand: Integer;
begin
  if FrequencyBox.ItemIndex < 0 then Exit;
  OldBand := ShownBand;
  Hz := QWord(PtrInt(FrequencyBox.Items.Objects[FrequencyBox.ItemIndex]));
  RunCommand('RIG_SET_FREQ ' + UIntToStr(Hz));
  { Refused, for example while transmitting: show the frequency still in use. }
  if (ConfirmedDial <> Hz) and (ConfirmedDial <> 0) then ShowDial(ConfirmedDial);
  if (OldBand <> 0) and (ShownBand <> OldBand) then
  begin
    { A slot decoded just before the change may not have been shown yet. }
    RunCommand('STATUS');
    ClearRows;
  end;
end;

{ Turning the wheel over a focused list would retune the radio by accident. }
procedure TFt8Console.DialWheel(Sender: TObject; Shift: TShiftState;
  WheelDelta: Integer; MousePos: TPoint; var Handled: Boolean);
begin
  Handled := not (Sender as TComboBox).DroppedDown;
end;

procedure TFt8Console.ReadDialClick(Sender: TObject);
begin
  RunCommand('RIG_FREQ');
end;

procedure TFt8Console.SetupClick(Sender: TObject);
var Values, Devices, Reply: TStringList; I, Mode: Integer;
begin
  Values := TStringList.Create;
  Devices := TStringList.Create;
  try
    try
      Reply := Request('GET_SETUP');
      try
        for I := 1 to Reply.Count - 2 do
          if Copy(Reply[I], 1, 4) = 'CFG' + #9 then
            Values.Add(Copy(Reply[I], 5, MaxInt));
      finally
        Reply.Free;
      end;
      { Without the lists the current radio and devices can only be kept. }
      Screen.Cursor := crHourGlass;
      try
        try
          Reply := Request('DEVICES');
          try
            Devices.Assign(Reply);
          finally
            Reply.Free;
          end;
        except
          on E: Exception do StatusLabel.Caption := E.Message;
        end;
      finally
        Screen.Cursor := crDefault;
      end;
      { Polling goes on behind the dialog; the server disables TX without it. }
      case EditServerSetup(Self, Values, Devices) of
        scServer:
          begin
            Mode := StrToInt(Values.Values['auto_seq']);
            RestartServer('SETUP ' + SetupHex(Values.Text), Mode, Values.Values['call']);
          end;
        scNotes:
          begin
            Request('SET_NOTES ' + SetupHex('ant=' + Values.Values['ant'] + #10
              + 'rig=' + Values.Values['rig'] + #10)).Free;
            StatusLabel.Caption := 'ANT and Rig saved';
          end;
      end;
    except
      on E: Exception do StatusLabel.Caption := E.Message;
    end;
  finally
    Devices.Free;
    Values.Free;
  end;
end;

procedure TFt8Console.RestartServer(const Command: string; ExpectedMode: Integer;
  const ExpectedCall: string);
var Attempt: Integer; Reply: TStringList; Reconnected, ResumeMonitor: Boolean;
  PreviousServer: string;
begin
  Screen.Cursor := crHourGlass;
  try
    try
      ResumeMonitor := Monitoring;
      PreviousServer := ServerId;
      Reply := Request(Command);
      try
        if Reply[0] <> 'OK RESTART' then
          raise Exception.Create('Server did not accept the restart');
        Reply.Clear;
        Reply.Add('OK RESET');
        Reply.Add('.');
        ShowResponse(Reply);
        PollTimer.Enabled := False;
        LiveTimer.Enabled := False;
        PendingPcm.Clear;
        LiveCursor := 0;
        Monitoring := False;
        Armed := False;
        MonitorButton.Caption := 'Monitor';
        ArmButton.Caption := 'Enable TX';
        LastTxSlot := '';
        LastWaterfallSlot := '';
      finally
        Reply.Free;
      end;
      AutoSeqMode := -1;
      Reconnected := False;
      for Attempt := 1 to 160 do
      begin
        if not DemoMode then Sleep(125);
        try
          Reply := Request('STATUS');
        except
          Continue;
        end;
        try
          if ((PreviousServer = '') or (Reply.IndexOf('SERVER_ID'#9 + PreviousServer) < 0))
              and ((ExpectedMode < 0) or (Reply.IndexOf('AUTOSEQ'#9 + IntToStr(ExpectedMode)) >= 0)) then
          begin
            ShowResponse(Reply);
            Reconnected := DemoMode or (ExpectedCall = '') or (OwnCall = ExpectedCall);
            Break;
          end;
        finally
          Reply.Free;
        end;
      end;
      if not Reconnected then
        raise Exception.Create('Server reconfiguration accepted. Press Monitor to reconnect.');
      RestoreState;
      InitialDialPending := True;
      if ResumeMonitor then RunCommand('MONITOR 1');
      if DemoMode then StatusLabel.Caption := 'DEMO | restarted with ' + 'AutoSeq ' + IntToStr(AutoSeqMode)
      else StatusLabel.Caption := 'Server restarted | ' + 'AutoSeq ' + IntToStr(AutoSeqMode);
    except
      on E: Exception do StatusLabel.Caption := E.Message;
    end;
  finally
    Screen.Cursor := crDefault;
  end;
end;

procedure TFt8Console.CQClick(Sender: TObject);
begin RunCommand('CQ'); end;
procedure TFt8Console.ResetClick(Sender: TObject);
begin
  RunCommand('RESET_RX');
end;
procedure TFt8Console.StopClick(Sender: TObject);
begin RunCommand('STOP'); end;

procedure TFt8Console.ResizeMessageColumns(Sender: TObject);
var Available, I: Integer;
begin
  if Assigned(SequenceGrid) and (SequenceGrid.ColCount >= 5) then
  begin
    Available := SequenceGrid.ClientWidth - 3;
    for I := 0 to 3 do Dec(Available, SequenceGrid.ColWidths[I]);
    Available := Max(60, Available);
    if SequenceGrid.ColWidths[4] <> Available then SequenceGrid.ColWidths[4] := Available;
  end;
  if Assigned(ProgressGrid) and (ProgressGrid.ColCount >= 2) then
  begin
    Available := Max(60, ProgressGrid.ClientWidth - ProgressGrid.ColWidths[0] - 3);
    if ProgressGrid.ColWidths[1] <> Available then ProgressGrid.ColWidths[1] := Available;
  end;
end;

procedure EnlargeMessageFont(AFont: TFont);
var BaseSize: Integer;
begin
  BaseSize := AFont.Size;
  if BaseSize <= 0 then BaseSize := Screen.SystemFont.Size;
  if BaseSize <= 0 then BaseSize := 9;
  AFont.Size := BaseSize + 1;
end;

const
  NewEntityColor = TColor($973869);
  { For a station worked on another band only. }
  LightEntityColor = TColor($F0C8DC);
  { Not worked today on this band, and worked on another band only. }
  GreenColor = TColor($7DCD6E);
  LightGreenColor = TColor($D0F0CD);
  { Received from 15 or 45 seconds on. }
  OddSlotColor = TColor($ECECEC);

procedure SetDecodeColors(ACanvas: TCanvas; Mark: TDxccMark; Shade: TWorkedMark = wmNone);
begin
  case Mark of
    dmOwnCall:
      begin
        ACanvas.Brush.Color := RGBToColor(250, 105, 95);
        ACanvas.Font.Color := clBlack;
      end;
    dmNewRow:
      if Shade = wmOtherBand then
      begin
        ACanvas.Brush.Color := LightEntityColor;
        ACanvas.Font.Color := clBlack;
      end
      else
      begin
        ACanvas.Brush.Color := NewEntityColor;
        ACanvas.Font.Color := clWhite;
      end;
  end;
end;

function EntityColor(Shade: TWorkedMark): TColor;
begin
  if Shade = wmOtherBand then Result := LightEntityColor else Result := NewEntityColor;
end;

procedure DrawDecodeTail(ACanvas: TCanvas; const Area: TRect; Color: TColor);
var Bar: TRect;
begin
  Bar := Area;
  Bar.Left := Max(Bar.Left, Bar.Right - 11);
  InflateRect(Bar, -2, -2);
  if (Bar.Right <= Bar.Left) or (Bar.Bottom <= Bar.Top) then Exit;
  ACanvas.Brush.Color := Color;
  ACanvas.FillRect(Bar);
end;

{ Look at the contact log while nothing else waits to be done. }
procedure TFt8Console.CheckWorked(Sender: TObject; var Done: Boolean);
var Band, Line: string; NewLog: Boolean;
begin
  if (Worked = nil) or (GetTickCount64 - WorkedChecked < 1000) then Exit;
  WorkedChecked := GetTickCount64;
  { 40 m is 40m in the log. }
  Band := Copy(BandBox.Text, 1, Pos(' ', BandBox.Text) - 1) + 'm';
  NewLog := TWorkedLog(Worked).Refresh;
  if NewLog and (Dxcc <> nil) then
    for Line in TWorkedLog(Worked).Contacts do
      Dxcc.AddContact(Copy(Line, 1, Pos(' ', Line) - 1), Copy(Line, Pos(' ', Line) + 1, MaxInt));
  if NewLog or (Band <> WorkedBand) then
  begin
    WorkedBand := Band;
    RxList.Invalidate;
    SequenceGrid.Invalidate;
  end;
end;

{ Shade is for green, where there is no other mark, and for purple. A station of a
  new entity loses its mark once the contact log of any day has it on this band, and
  is light purple if the log has it on another band only. So is a station whose
  entity is confirmed, but has no contact on this band. }
function TFt8Console.DecodeMark(const MessageText: string; out Shade: TWorkedMark): TDxccMark;
var Call: string;
begin
  Shade := wmNone;
  Result := dmNone;
  if Dxcc <> nil then Result := Dxcc.Classify(MessageText, OwnCall);
  if (Worked = nil) or (Result = dmOwnCall) then Exit;
  Call := SenderCall(MessageText);
  if Result = dmNone then
  begin
    if (Dxcc <> nil) and (WorkedBand <> '') and Dxcc.NewOnBand(Call, WorkedBand) then
      Result := Dxcc.Classify(MessageText, OwnCall, True);
    if Result = dmNone then Shade := TWorkedLog(Worked).Mark(Call, WorkedBand)
    else Shade := wmOtherBand;
  end
  else
  begin
    Shade := TWorkedLog(Worked).MarkEver(Call, WorkedBand);
    if Shade = wmNone then Result := dmNone;
  end;
end;

{ Painting only asks for the entities. They are looked up when nothing else waits,
  and decoding goes on in the server's own process. }
procedure TFt8Console.FindEntities(Sender: TObject; var Done: Boolean);
var Call: string;
begin
  if (UnknownEntities = nil) or (UnknownEntities.Count = 0) or (Dxcc = nil) then Exit;
  for Call in UnknownEntities do KnownEntities.Add(Call + '=' + Dxcc.Entity(Call));
  UnknownEntities.Clear;
  RxList.Invalidate;
end;

procedure TFt8Console.DrawRxItem(Control: TWinControl; Index: Integer;
  ARect: TRect; State: TOwnerDrawState);
var
  Item, Prefix: string;
  BodyStart, X: Integer;
  Style: TTextStyle;
  Mark: TDxccMark;
  Shade: TWorkedMark;
  Tail: TColor;
  Call: string;
  Place: Integer;
begin
  if (Index < 0) or (Index >= RxList.Items.Count) then Exit;
  Item := RxList.Items[Index];
  BodyStart := Pos(' Hz  ', Item);
  if BodyStart > 0 then Inc(BodyStart, Length(' Hz  '));
  Mark := dmNone;
  Shade := wmNone;
  if BodyStart > 0 then Mark := DecodeMark(Copy(Item, BodyStart, MaxInt), Shade);
  with RxList.Canvas do
  begin
    Font.Assign(RxList.Font);
    if odSelected in State then
    begin
      Brush.Color := clHighlight;
      Font.Color := clHighlightText;
    end
    else
    begin
      if RxList.Items.Objects[Index] <> nil then Brush.Color := OddSlotColor
      else Brush.Color := RxList.Color;
      Font.Color := clWindowText;
    end;
    SetDecodeColors(RxList.Canvas, Mark, Shade);
    { The other colours come first: green only where there is none of them. }
    Tail := clNone;
    if Mark = dmNewTail then Tail := EntityColor(Shade)
    else if Mark = dmNone then
      case Shade of
        wmNewOnBand: Tail := GreenColor;
        wmOtherBand: Tail := LightGreenColor;
      end;
    { Like purple, green fills the row of a station that calls CQ or ends a contact. }
    if (Mark = dmNone) and (Tail <> clNone) and (Dxcc <> nil)
      and (Dxcc.Classify(Copy(Item, BodyStart, MaxInt), OwnCall, True) = dmNewRow) then
    begin
      if not (odSelected in State) then Brush.Color := Tail;
      Tail := clNone;
    end;
    FillRect(ARect);
    Style := TextStyle;
    Style.Alignment := taLeftJustify;
    Style.Layout := tlCenter;
    Style.Opaque := False;
    Style.SingleLine := True;
    Style.Clipping := True;
    X := ARect.Left + 2;
    if BodyStart > 0 then
    begin
      Prefix := Copy(Item, 1, BodyStart - 1);
      TextRect(ARect, X, ARect.Top, Prefix, Style);
      Inc(X, TextWidth(Prefix));
      EnlargeMessageFont(Font);
      Item := Copy(Item, BodyStart, MaxInt);
    end;
    TextRect(ARect, X, ARect.Top, Item, Style);
    Call := '';
    if BodyStart > 0 then Call := SenderCall(Item);
    if Call <> '' then
    begin
      { Sorted, so a search for CALL= ends at the entry. }
      KnownEntities.Find(Call + '=', Place);
      if (Place < KnownEntities.Count) and (Pos(Call + '=', KnownEntities[Place]) = 1) then
      begin
        X := Max(ARect.Left + EntityLeft, X + TextWidth(Item) + 8);
        Font.Name := 'Segoe UI';
        Font.Size := RxList.Font.Size;
        TextRect(ARect, X, ARect.Top, Copy(KnownEntities[Place], Length(Call) + 2, MaxInt), Style);
      end
      else UnknownEntities.Add(Call);
    end;
    if Tail <> clNone then DrawDecodeTail(RxList.Canvas, ARect, Tail);
  end;
end;

procedure TFt8Console.PrepareSequenceCell(Sender: TObject; ACol, ARow: Integer;
  AState: TGridDrawState);
var Mark: TDxccMark; Shade: TWorkedMark;
begin
  if ARow = 0 then Exit;
  { The newest row is the selected one. Its colour must not depend on that. }
  SequenceGrid.Canvas.Brush.Color := clWindow;
  SequenceGrid.Canvas.Font.Color := clWindowText;
  if SequenceGrid.Cells[1, ARow] = 'RX' then
  begin
    if SequenceGrid.Objects[0, ARow] = TObject(PtrUInt(NameMark)) then
      SetDecodeColors(SequenceGrid.Canvas, dmOwnCall)
    else if SequenceGrid.Objects[0, ARow] = TObject(PtrUInt(ClickMark)) then
      { Close to the colour of calls to this station, but lighter. }
      SequenceGrid.Canvas.Brush.Color := RGBToColor(255, 170, 125)
    else
    begin
      Mark := DecodeMark(SequenceGrid.Cells[4, ARow], Shade);
      SetDecodeColors(SequenceGrid.Canvas, Mark, Shade);
    end;
    if ACol = 4 then EnlargeMessageFont(SequenceGrid.Canvas.Font);
  end
  else if SequenceGrid.Cells[1, ARow] <> '' then
  begin
    { Own transmissions; grey if cut off or not sent. }
    if SequenceGrid.Objects[0, ARow] = TObject(PtrUInt(FailMark)) then
      SequenceGrid.Canvas.Brush.Color := RGBToColor(130, 130, 130)
    else SequenceGrid.Canvas.Brush.Color := RGBToColor(0, 120, 215);
    SequenceGrid.Canvas.Font.Color := clWhite;
  end;
end;

procedure TFt8Console.DrawSequenceCell(Sender: TObject; ACol, ARow: Integer;
  ARect: TRect; AState: TGridDrawState);
var Shade: TWorkedMark;
begin
  if (ACol = 4) and (ARow > 0)
      and (SequenceGrid.Cells[1, ARow] = 'RX')
      and (DecodeMark(SequenceGrid.Cells[4, ARow], Shade) = dmNewTail) then
    DrawDecodeTail(SequenceGrid.Canvas, ARect, EntityColor(Shade));
end;

procedure TFt8Console.RemovePreview;
begin
  while PreviewRows > 0 do
  begin
    RxSelections.Delete(RxSelections.Count - 1);
    RxList.Items.Delete(RxList.Items.Count - 1);
    Dec(PreviewRows);
  end;
  if Pos('early:', DisplayedRxSlot) = 1 then DisplayedRxSlot := '';
end;

{ The server still reports its last slot; LastFinalRxSlot keeps it from being
  listed again. }
procedure TFt8Console.ClearRows;
begin
  RxList.Clear;
  RxSelections.Clear;
  DisplayedRxSlot := '';
  PreviewRows := 0;
end;

procedure TFt8Console.ClearReceived;
begin
  ClearRows;
  LastFinalRxSlot := '';
end;

procedure TFt8Console.SelectClick(Sender: TObject);
var Key, SlotId, Index: string; Separator: Integer;
begin
  if RxList.ItemIndex < 0 then Exit;
  Key := RxSelections[RxList.ItemIndex];
  if Key = '' then Exit;
  ClickedText := RxList.Items[RxList.ItemIndex];
  Delete(ClickedText, 1, Pos(' Hz  ', ClickedText) + 4);
  TxText := '';
  if RxHistory then
    RunCommand('SELECT ' + Key)
  else
  begin
    Separator := Pos(' ', Key);
    SlotId := Copy(Key, 1, Separator - 1);
    if SlotId <> LastFinalRxSlot then Exit;
    Index := Copy(Key, Separator + 1, MaxInt);
    if SequenceCalls then Index := Key;
    RunCommand('SELECT ' + Index);
  end;
  { Choosing a station is the decision to call it. Without a message to send
    (row refused, or the contact is complete) enabling would start a CQ. }
  if (TxText <> '') and not Armed then EnableTx;
end;

destructor TFt8Console.Destroy;
begin
  Application.RemoveAllHandlersOfObject(Self);
  FreeAndNil(Worked);
  FreeAndNil(KnownEntities);
  FreeAndNil(UnknownEntities);
  LiveTimer.Enabled := False;
  PendingPcm.Free;
  RxSelections.Free;
  FreeAndNil(Dxcc);
  SeenSequenceRows.Free;
  DemoSettings.Free;
  inherited Destroy;
end;

procedure TFt8Console.FormShown(Sender: TObject);
var WorkArea: TRect;
begin
  if WaterfallOpened then Exit;
  WaterfallOpened := True;
  WorkArea := Monitor.WorkareaRect;
  if Width + Waterfall.Width + 20 <= WorkArea.Right - WorkArea.Left then
    Left := EnsureRange(Left, WorkArea.Left, WorkArea.Right - Width - Waterfall.Width - 20);
  Waterfall.Left := EnsureRange(Left + Width + 12, WorkArea.Left,
    Max(WorkArea.Left, WorkArea.Right - Waterfall.Width));
  Waterfall.Top := EnsureRange(Top, WorkArea.Top,
    Max(WorkArea.Top, WorkArea.Bottom - Waterfall.Height));
  Waterfall.Show;
  if not DemoMode then
  begin
    InitialDialPending := True;
    try
      EnsureServer;
      PollStatus(Sender);
      RestoreState;
      if not Monitoring then RunCommand('MONITOR 1');
    except
      on E: Exception do StatusLabel.Caption := E.Message;
    end;
  end;
end;

function TFt8Console.LocalServer: Boolean;
begin
  Result := not DemoMode and (Copy(Host, 1, 4) = '127.');
end;

{ Use a running server, or start the configured one on this computer. }
procedure TFt8Console.EnsureServer;
var Server: TProcess; ExePath, ConfigPath, BaseDir: string; Started: QWord;
begin
  try
    Request('STATUS').Free;
    Exit;
  except
    on E: EServerAbsent do
      if not LocalServer or (ServerExe = '') then raise;
  end;
  BaseDir := ExtractFilePath(ParamStr(0));
  ExePath := ExpandFileName(CreateAbsolutePath(ServerExe, BaseDir));
  ConfigPath := ExpandFileName(CreateAbsolutePath(ServerConfig, BaseDir));
  if not FileExists(ExePath) then raise Exception.Create('Server not found: ' + ExePath);
  if not FileExists(ConfigPath) then
    raise Exception.Create('Server settings not found: ' + ConfigPath);
  StatusLabel.Caption := 'Starting the FT8 server…';
  StatusLabel.Update;
  Screen.Cursor := crHourGlass;
  Server := TProcess.Create(nil);
  try
    Server.Executable := ExePath;
    Server.Parameters.Add(ExtractFileName(ConfigPath));
    Server.CurrentDirectory := ExtractFileDir(ConfigPath);
    Server.Options := [poNoConsole];
    Server.Execute;
    Started := GetTickCount64;
    repeat
      Sleep(200);
      try
        Request('STATUS').Free;
        Exit;
      except
        on E: EServerAbsent do ;
      end;
    until not Server.Running or (GetTickCount64 - Started > 15000);
    raise Exception.Create('The FT8 server did not start. Check ' + ConfigPath);
  finally
    Server.Free;
    Screen.Cursor := crDefault;
  end;
end;

{ The server ends with the console: it stops any transmission and releases PTT. }
procedure TFt8Console.FormClosing(Sender: TObject; var CloseAction: TCloseAction);
var Started: QWord;
begin
  SaveState;
  if not LocalServer then Exit;
  PollTimer.Enabled := False;
  LiveTimer.Enabled := False;
  try
    Request('SHUTDOWN').Free;
    { The port closes once every worker has ended and PTT has been released. }
    Hide;
    Started := GetTickCount64;
    while PortOpen(Port) and (GetTickCount64 - Started < 20000) do Sleep(50);
    if PortOpen(Port) then
      raise Exception.Create('it is still running.');
  except
    on E: EServerAbsent do ;
    on E: Exception do
      if MessageDlg('The server did not stop: ' + E.Message + LineEnding
        + 'Check that the radio is receiving. Close the console anyway?',
        mtWarning, [mbYes, mbNo], 0) <> mrYes then
      begin
        CloseAction := caNone;
        Show;
        PollTimer.Enabled := True;
      end;
  end;
end;

procedure TFt8Console.WaterfallClick(Sender: TObject);
begin
  if not Waterfall.Visible then
  begin
    PendingPcm.Clear;
    LiveCursor := 0;
    Waterfall.Show;
  end;
  Waterfall.BringToFront;
end;

procedure TFt8Console.WaterfallMouseDown(Sender: TObject; Button: TMouseButton;
  Shift: TShiftState; X, Y: Integer);
var Hz: Integer;
begin
  if (Button <> mbLeft) or (Waterfall.ClientWidth < 2) then Exit;
  Hz := Round(200 + EnsureRange(X, 0, Waterfall.ClientWidth - 1) * 2800 /
    (Waterfall.ClientWidth - 1));
  RunCommand('SET_TX_HZ ' + IntToStr(Hz));
  SaveState;
end;

{ The TX frequency and slot. Kept apart from the ini, which the user edits and
  which holds the token. Also written at each change, for an unexpected end. }
procedure TFt8Console.SaveState;
var State: TIniFile;
begin
  { Nothing is known before the server has answered. }
  if DemoMode or (TxParity = '') then Exit;
  try
    State := TIniFile.Create(ChangeFileExt(ParamStr(0), '.state'));
    try
      State.WriteInteger('tx', 'hz', Round(TxHz));
      if TxParity <> 'any' then State.WriteString('tx', 'parity', TxParity);
    finally
      State.Free;
    end;
  except
    on E: Exception do StatusLabel.Caption := 'TX settings not saved: ' + E.Message;
  end;
end;

{ A restarted server begins with the values of its configuration. One that is
  already receiving or sending keeps its own. }
procedure TFt8Console.RestoreState;
var State: TIniFile; Hz: Integer; Parity: string;
begin
  if DemoMode or Monitoring or Armed then Exit;
  State := TIniFile.Create(ChangeFileExt(ParamStr(0), '.state'));
  try
    Hz := State.ReadInteger('tx', 'hz', 0);
    Parity := State.ReadString('tx', 'parity', '');
  finally
    State.Free;
  end;
  if (Hz >= 200) and (Hz <= 3000) and (Hz <> Round(TxHz)) then
    RunCommand('SET_TX_HZ ' + IntToStr(Hz));
  if ((Parity = 'even') or (Parity = 'odd')) and (Parity <> TxParity) then
    RunCommand('SET_TX_PARITY ' + Parity);
end;

procedure TFt8Console.PollLive(Sender: TObject);
var Lines: TStringList; I, Separator: Integer; Command, Payload: string; Id: QWord;
begin
  if not Waterfall.Visible or Transmitting then Exit;
  try
    if LiveSlotIds then Command := 'LIVE_SLOTS ' else Command := 'LIVE ';
    Lines := Request(Command + UIntToStr(LiveCursor));
    try
      if Lines.IndexOf('LIVE_BLOCKED') >= 0 then
      begin
        PendingPcm.Clear;
        Exit;
      end;
      for I := 1 to Lines.Count - 2 do
      begin
        if Copy(Lines[I], 1, 4) <> 'PCM' + #9 then Continue;
        Payload := Copy(Lines[I], 5, MaxInt);
        Separator := Pos(#9, Payload);
        if Separator = 0 then Continue;
        Id := StrToQWordDef(Copy(Payload, 1, Separator - 1), 0);
        if Id = 0 then Continue;
        Delete(Payload, 1, Separator);
        Separator := Pos(#9, Payload);
        if Length(Payload) - Separator <> 3200 then Continue;
        if Separator = 0 then Payload := '0' + #9 + Payload;
        PendingPcm.Add(Payload);
        LiveCursor := Id;
      end;
    finally
      Lines.Free;
    end;
    while PendingPcm.Count > 20 do PendingPcm.Delete(0);
    if PendingPcm.Count > 0 then
    begin
      Payload := PendingPcm[0];
      Separator := Pos(#9, Payload);
      Waterfall.AddPcmHex(Copy(Payload, Separator + 1, MaxInt),
        StrToQWordDef(Copy(Payload, 1, Separator - 1), 0));
      PendingPcm.Delete(0);
    end;
  except
    on E: Exception do
    begin
      PendingPcm.Clear;
      StatusLabel.Caption := E.Message;
    end;
  end;
end;

{$I demoscreen.inc}

end.
