procedure TFt8Console.StartDemo;
begin
  Caption := 'FT8 Console — OFFLINE DEMO';
  DemoDial := '14074000';
  DemoSettings := TStringList.Create;
  DemoSettings.Add('mode=np');
  DemoSettings.Add('name=TAROYAMA');
  DemoSettings.Add('auto_seq=0');
  DemoPlan := DemoCQText;
  DemoHaveSlot := True;
  DemoSlot := 1;
  DemoSpectrum;
  RunCommand('RIG_FREQ');
  RunCommand('STATUS');
end;

procedure TFt8Console.DemoSpectrum;
const Carriers: array[0..5] of Integer = (76, 135, 236, 313, 429, 467);
var Bitmap: TBitmap; X, Y, I, Tone, Distance, Bright, Signal: Integer;
begin
  Bitmap := TBitmap.Create;
  try
    Bitmap.SetSize(520, 120);
    for Y := 0 to 119 do
      for X := 0 to 519 do
      begin
        Bright := (X * 119 + Y * 83 + X * Y * 11) mod 50 + 24;
        Signal := 0;
        for I := Low(Carriers) to High(Carriers) do
          if (Y > 9 + 2 * I) and (Y < 110 - I) then
          begin
            Tone := ((Y + I + DemoStep * 3) div 2 * (I + 5) + Y div 7) mod 8;
            Distance := Abs(X - Carriers[I] - Tone);
            Signal := Max(Signal, 145 - 16 * I - 32 * Distance);
          end;
        Inc(Bright, Signal);
        Bitmap.Canvas.Pixels[X, Y] := RGBToColor(Bright div 6, Bright, 52 + Bright div 2);
      end;
    Bitmap.Canvas.Brush.Color := RGBToColor(8, 16, 30);
    Bitmap.Canvas.Font.Color := clWhite;
    Bitmap.Canvas.TextOut(7, 6, '200–3000 Hz  |  simulated FT8 waterfall');
    Waterfall.ShowSnapshot(Bitmap);
  finally
    Bitmap.Free;
  end;
end;

function TFt8Console.DemoCQText: string;
var Scope: string;
begin
  if DemoSettings.Values['mode'] = 'np' then Scope := 'NP'
  else Scope := DemoSettings.Values['cq_scope'];
  Result := 'CQ ';
  if Scope <> '' then Result := Result + Scope + ' ';
  Result := Result + 'JA1ABC';
  if DemoSettings.Values['cq_grid'] <> 'false' then Result := Result + ' PM95';
end;

function TFt8Console.DemoRequest(const Command: string): TStringList;
const
  Messages: array[0..6] of string = (
    'CQ NP JA3XYZ PM74', 'CQ JA2DEF PM84', 'JA1ABC JA3XYZ -08',
    'JA1ABC JA3XYZ RRR', 'OP JIROYAMA73', 'CQ NP JA6QRS PM53', 'JA2DEF JA7RST -11');
  Rows: array[0..6] of string = (
    '-08'#9'1470.0', '-15'#9'1884.0', '-09'#9'1470.0',
    '-10'#9'1470.0', '-12'#9'1470.0', '-17'#9'2514.0', '-11'#9'1470.0');
var I, Selected, Frequency: Integer;
begin
  Result := TStringList.Create;
  if Command = 'GET_SETUP' then
  begin
    Result.Add('OK SETUP');
    for I := 0 to DemoSettings.Count - 1 do
      Result.Add('CFG'#9 + DemoSettings[I]);
    Result.Add('.');
    Exit;
  end;
  if (Command = 'RESTART') or (Pos('SET_AUTOSEQ ', Command) = 1)
    or (Pos('SETUP ', Command) = 1) then
  begin
    if Pos('SETUP ', Command) = 1 then
    begin
      DemoSettings.Text := SetupUnhex(Copy(Command, 7, MaxInt));
      DemoAutoSeq := StrToInt(DemoSettings.Values['auto_seq']);
    end
    else if Pos('SET_AUTOSEQ ', Command) = 1 then
    begin
      DemoAutoSeq := StrToInt(Copy(Command, 13, MaxInt));
      DemoSettings.Values['auto_seq'] := IntToStr(DemoAutoSeq);
    end;
    DemoPlan := '';
    DemoMonitor := False;
    DemoArmed := False;
    DemoSent := '';
    DemoStep := 0;
    DemoRxStep := 0;
    DemoWatch := 0;
    DemoHaveSlot := False;
    Result.Add('OK RESTART');
    Result.Add('AUTOSEQ'#9 + IntToStr(DemoAutoSeq));
    Result.Add('.');
    Exit;
  end;
  if (Command = 'RIG_FREQ') or (Pos('RIG_SET_FREQ ', Command) = 1) then
  begin
    if Command <> 'RIG_FREQ' then DemoDial := Copy(Command, 14, MaxInt);
    Result.Add('OK RIG_FREQ');
    Result.Add('FREQ'#9 + DemoDial);
  end
  else
  begin
    if Pos('STATUS', Command) = 1 then
    begin
      Inc(DemoPolls);
      if DemoPolls mod 4 = 0 then
      begin
        if DemoArmed and (DemoPlan <> '') and Odd(DemoPolls div 4) then
        begin
          DemoSent := DemoPlan;
          Inc(DemoSentSlot);
          Inc(DemoStep);
          if DemoStep >= 3 then DemoPlan := '';
        end
        else if DemoMonitor then
        begin
          DemoHaveSlot := True;
          Inc(DemoSlot);
          DemoRxStep := DemoStep;
          case DemoStep of
            1: DemoPlan := 'JA3XYZ JA1ABC R-12';
            2: DemoPlan := 'OP TAROYAMA73';
          end;
          DemoSpectrum;
        end;
      end;
    end;
    case Command of
      'MONITOR 0': DemoMonitor := False;
      'MONITOR 1': DemoMonitor := True;
      'ARM_TX 0': DemoArmed := False;
      'ARM_TX 1': DemoArmed := True;
      'CQ': begin DemoPlan := DemoCQText; DemoStep := 0; DemoWatch := 0; end;
      'STOP', 'RIG_RX': begin DemoPlan := ''; DemoStep := 0; DemoWatch := 0; DemoArmed := False; end;
      'RESET_RX': begin DemoHaveSlot := False; DemoPlan := ''; DemoStep := 0; DemoWatch := 0; DemoMonitor := False; DemoArmed := False; DemoSent := ''; end;
    else
      if Pos('SET_TX_HZ ', Command) = 1 then
      begin
        Frequency := StrToIntDef(Copy(Command, 11, MaxInt), -1);
        if (Frequency >= 200) and (Frequency <= 3000) then TxHz := Frequency;
      end
      else if Pos('SELECT ', Command) = 1 then
      begin
        Selected := StrToIntDef(Copy(Command, 8, MaxInt), -1);
        case Selected of
          0, 2..4: begin DemoPlan := 'JA3XYZ JA1ABC -12'; DemoWatch := 1470; end;
          1: begin DemoPlan := 'JA2DEF JA1ABC -15'; DemoWatch := 1884; end;
          5: begin DemoPlan := 'JA6QRS JA1ABC -17'; DemoWatch := 2514; end;
        end;
        DemoStep := 0;
      end

    end;
    if DemoHaveSlot then
    begin
      Result.Add('OK SLOT');
      Result.Add('RX_SLOT'#9 + IntToStr(DemoSlot));
      for I := Low(Messages) to High(Messages) do
        if (I in [0, 1, 5, 6]) or ((DemoRxStep > 0) and (I = DemoRxStep + 1)) then
          Result.Add('RX'#9 + IntToStr(I) + #9 + Rows[I] + #9 + Messages[I]);
    end
    else if Command = 'RESET_RX' then Result.Add('OK RESET')
    else Result.Add('OK WAIT');
    Result.Add('AUTOSEQ'#9 + IntToStr(DemoAutoSeq));
    Result.Add('AUTO_RUN'#9 + IntToStr(Ord(DemoMonitor)) + #9 + IntToStr(Ord(DemoArmed)) + #9'IDLE');
    if DemoSent <> '' then Result.Add('TX_DONE'#9 + IntToStr(DemoSentSlot) + #9 +
      IntToStr(Round(TxHz)) + #9 + DemoSent);
    Result.Add('TX_HZ'#9 + IntToStr(Round(TxHz)));
    if DemoWatch > 0 then Result.Add('WATCH_HZ'#9 + IntToStr(DemoWatch));
    if DemoPlan <> '' then Result.Add('TX'#9 + IntToStr(Round(TxHz)) + #9 + DemoPlan);
  end;
  Result.Add('.');
end;
